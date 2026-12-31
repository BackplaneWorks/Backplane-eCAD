//! Remote Symbols uses a private browser window and the project's library tables.
#[path = "remote_provider.rs"]
mod provider;
use super::{Ask, EditorMode, KicadBloodPane};
use crate::editors::{
    lib_tables,
    sexpr::{self, Sexpr, list, quote},
};
use gpui::{Context, PromptLevel, Window};
use provider::{Asset, Panel, Transfer};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub(super) fn providers() -> Vec<String> {
    let env = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let config = env("KICAD_CONFIG_HOME").or_else(|| {
        if cfg!(windows) {
            Some(env("APPDATA")?.join("kicad"))
        } else if cfg!(target_os = "macos") {
            Some(env("HOME")?.join("Library/Preferences/kicad"))
        } else {
            Some(
                env("XDG_CONFIG_HOME")
                    .or_else(|| Some(env("HOME")?.join(".config")))?
                    .join("kicad"),
            )
        }
    });
    let json = config
        .and_then(|p| fs::read(p.join("10.99/eeschema.json")).ok())
        .and_then(|d| serde_json::from_slice::<serde_json::Value>(&d).ok())
        .unwrap_or_default();
    json["remote_symbols"]["providers"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| row["metadata_url"].as_str())
        .filter(|url| provider::endpoint(url).is_ok())
        .map(String::from)
        .collect()
}

fn io(e: std::io::Error) -> String {
    e.to_string()
}
fn label(raw: &str) -> String {
    let s: String = raw
        .chars()
        .take(60)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() { "parts".into() } else { s }
}
fn parse(asset: &Asset) -> Result<Sexpr, String> {
    sexpr::parse(std::str::from_utf8(&asset.bytes).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}
fn validate(asset: &Asset) -> Result<(), String> {
    match asset.kind.as_str() {
        "symbol" => {
            let lib = parse(asset)?;
            if lib.key() != "kicad_symbol_lib"
                || lib.all("symbol").filter(|s| s.arg(0) == asset.name).count() != 1
            {
                return Err("Expected one matching symbol in the download".into());
            }
        }
        "footprint" => {
            let fp = parse(asset)?;
            if fp.key() != "footprint" || fp.arg(0) != asset.name {
                return Err("Downloaded footprint name differs from the catalog".into());
            }
        }
        "3dmodel" if asset.bytes.starts_with(b"ISO-10303-21") => {}
        "spice" if std::str::from_utf8(&asset.bytes).is_ok() => {}
        _ => return Err(format!("Invalid {} payload", asset.kind)),
    }
    Ok(())
}
type Saved = BTreeMap<(String, String, [u8; 32]), String>;
fn key(a: &Asset) -> (String, String, [u8; 32]) {
    (
        a.kind.clone(),
        a.name.clone(),
        Sha256::digest(&a.bytes).into(),
    )
}

// Validate both table edits before publishing either one. A failed second
// edit can roll back the first only if nobody has touched it since.
struct TableEdit {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Vec<u8>,
}

impl TableEdit {
    fn prepare(
        project: &Path,
        scratch: &Path,
        name: &str,
        nick: &str,
        uri: &str,
    ) -> Result<Self, String> {
        let path = project.join(name);
        let copy = scratch.join(name);
        let before = match fs::read(&path) {
            Ok(bytes) => {
                fs::write(&copy, &bytes).map_err(io)?;
                Some(bytes)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(io(e)),
        };
        lib_tables::register_library(&copy, nick, uri, "KiCad")?;
        Ok(Self {
            path,
            before,
            after: fs::read(copy).map_err(io)?,
        })
    }

    fn apply(&self) -> Result<(), String> {
        if let Some(old) = &self.before {
            return crate::engine::replace_unchanged(&self.path, old, &self.after).map_err(io);
        }
        use std::io::Write;
        let mut tmp = tempfile::NamedTempFile::new_in(self.path.parent().unwrap()).map_err(io)?;
        tmp.write_all(&self.after).map_err(io)?;
        tmp.persist_noclobber(&self.path).map_err(|e| io(e.error))?;
        Ok(())
    }

    fn undo(&self) -> Result<(), String> {
        if let Some(old) = &self.before {
            return crate::engine::replace_unchanged(&self.path, &self.after, old).map_err(io);
        }
        if fs::read(&self.path).map_err(io)? != self.after {
            return Err(format!("{} changed during import", self.path.display()));
        }
        fs::remove_file(&self.path).map_err(io)
    }
}

// Each accepted bundle gets its own directory. A later transfer of the same
// part in a provider session can place it without rewriting the library.
fn save(project: &Path, transfer: &Transfer, saved: &mut Saved) -> Result<Option<String>, String> {
    let symbol = transfer.assets.iter().find(|a| a.kind == "symbol");
    let placed = || symbol.map(key);
    if transfer.assets.iter().all(|a| saved.contains_key(&key(a))) {
        return Ok(placed().and_then(|k| saved.get(&k).cloned()));
    }
    for a in &transfer.assets {
        validate(a)?
    }
    let root = project.join("RemoteLibrary");
    if root.is_symlink() {
        return Err("RemoteLibrary is a symbolic link".into());
    }
    fs::create_dir_all(&root).map_err(io)?;
    let nickname = format!("remote_{}", label(&transfer.library));
    let mut index = 1;
    let (nick, folder) = loop {
        let nick = if index == 1 {
            nickname.clone()
        } else {
            format!("{nickname}_{index}")
        };
        index += 1;
        let folder = root.join(&nick);
        if lib_tables::has_nickname(&project.join(lib_tables::SYM), &nick)?
            || lib_tables::has_nickname(&project.join(lib_tables::FP), &nick)?
        {
            continue;
        }
        match fs::create_dir(&folder) {
            Ok(()) => break (nick, folder),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(io(e)),
        }
    };
    let mut keep = false;
    let mut created = Vec::new();
    let pretty = folder.join(format!("{nick}.pretty"));
    let result = (|| -> Result<(), String> {
        let uri = format!("${{KIPRJMOD}}/RemoteLibrary/{nick}");
        let symbols = folder.join(format!("{nick}.kicad_sym"));
        let footprints: Vec<_> = transfer
            .assets
            .iter()
            .filter(|a| a.kind == "footprint")
            .collect();
        let models: Vec<_> = transfer
            .assets
            .iter()
            .filter(|a| a.kind == "3dmodel")
            .collect();
        let mut write = |file: PathBuf, bytes: &[u8]| {
            use std::io::Write;
            let mut output = fs::File::create_new(&file).map_err(io)?;
            created.push((file, Sha256::digest(bytes)));
            output.write_all(bytes).map_err(io)
        };
        let mut library = None;
        if !footprints.is_empty() {
            fs::create_dir(&pretty).map_err(io)?
        }
        for a in &transfer.assets {
            match a.kind.as_str() {
                "symbol" => {
                    let lib = parse(a)?;
                    let mut part = lib
                        .all("symbol")
                        .find(|s| s.arg(0) == a.name)
                        .ok_or("Missing symbol")?
                        .clone();
                    if !footprints.is_empty() {
                        let links = footprints
                            .iter()
                            .map(|fp| list("footprint", [quote(&format!("{nick}:{}", fp.name))]));
                        part.set(list("associated_footprints", links));
                    }
                    let target = library.get_or_insert_with(|| {
                        let mut base = lib.clone();
                        base.items_mut().retain(|s| s.key() != "symbol");
                        base
                    });
                    if target.all("symbol").any(|s| s.arg(0) == a.name) {
                        return Err("Duplicate symbol in bundle".into());
                    }
                    target.items_mut().push(part);
                }
                "footprint" => {
                    let mut fp = parse(a)?;
                    if models.len() == 1 {
                        let model = quote(&format!("{uri}/{}.step", label(&models[0].name)));
                        if let Some(old) = fp.get_mut("model") {
                            *old.items_mut().get_mut(1).ok_or("Missing model path")? = model;
                        } else {
                            fp.items_mut().push(list("model", [model]));
                        }
                    }
                    write(
                        pretty.join(format!("{}.kicad_mod", a.name)),
                        fp.to_file().as_bytes(),
                    )?;
                }
                "3dmodel" => write(folder.join(format!("{}.step", label(&a.name))), &a.bytes)?,
                "spice" => write(folder.join(format!("{}.cir", label(&a.name))), &a.bytes)?,
                _ => return Err("Unknown remote asset".into()),
            }
        }
        if let Some(lib) = library {
            write(symbols, lib.to_file().as_bytes())?
        }
        let scratch = tempfile::tempdir_in(&root).map_err(io)?;
        let mut edits = Vec::new();
        if !footprints.is_empty() {
            edits.push(TableEdit::prepare(
                project,
                scratch.path(),
                lib_tables::FP,
                &nick,
                &format!("{uri}/{nick}.pretty"),
            )?);
        }
        if symbol.is_some() {
            edits.push(TableEdit::prepare(
                project,
                scratch.path(),
                lib_tables::SYM,
                &nick,
                &format!("{uri}/{nick}.kicad_sym"),
            )?);
        }
        for (i, edit) in edits.iter().enumerate() {
            if let Err(e) = edit.apply() {
                for old in edits[..i].iter().rev() {
                    if let Err(reason) = old.undo() {
                        keep = true;
                        return Err(format!(
                            "{e}. Kept {} because rollback failed. {reason}",
                            folder.display()
                        ));
                    }
                }
                return Err(e);
            }
        }
        Ok(())
    })();
    if result.is_err() && !keep {
        // Preserve files added or edited by another writer during the import.
        for (file, digest) in created {
            if fs::read(&file).is_ok_and(|current| Sha256::digest(current) == digest) {
                fs::remove_file(file).map_err(io)?;
            }
        }
        if pretty.is_dir() {
            fs::remove_dir(pretty).map_err(io)?;
        }
        fs::remove_dir(&folder).map_err(io)?;
    }
    result?;
    for a in &transfer.assets {
        saved.insert(key(a), format!("{nick}:{}", a.name));
    }
    Ok(placed().and_then(|k| saved.get(&k).cloned()))
}

impl KicadBloodPane {
    fn accept_remote_symbol(
        &mut self,
        symbol: Option<String>,
        place: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if let Some(id) = symbol {
            if place && (self.mode() != EditorMode::Schematic || self.sheet()?.tools.busy()) {
                return Err("Finish the active tool before placing a symbol".into());
            }
            self.open_symbol_browser(false, cx);
            if place {
                self.use_symbol(id, Default::default())
            } else {
                self.symbol_browser.close()
            }
        }
        Ok(())
    }
    pub(super) fn ask_remote_symbols(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Open a schematic first".into());
        }
        self.ask(Ask::RemoteProvider, "");
        Ok(())
    }
    pub(super) fn remote_symbols(
        &mut self,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        provider::endpoint(&url)?;
        let project = self
            .design_block_project_dir(cx)
            .ok_or("Open a project or save the schematic first")?;
        let origin = self.schematic_root_path().ok_or("Open a schematic first")?;
        cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let run = async {
                let mut panel = executor
                    .spawn(async move { Panel::open(&url, true) })
                    .await?;
                let mut saved = Saved::new();
                loop {
                    if this
                        .update_in(cx, |pane, _, _| {
                            pane.schematic_root_path().as_ref() == Some(&origin)
                        })
                        .ok()
                        != Some(true)
                    {
                        return Ok::<(), String>(());
                    }
                    let (back, request) = executor
                        .spawn(async move {
                            let request = panel.next();
                            (panel, request)
                        })
                        .await;
                    panel = back;
                    let Some(transfer) = request? else {
                        executor.timer(std::time::Duration::from_millis(150)).await;
                        continue;
                    };
                    let place = transfer.place;
                    let summary = transfer
                        .assets
                        .iter()
                        .map(|a| format!("{}  {}", a.kind, a.name))
                        .collect::<Vec<_>>()
                        .join("\n");
                    let accepted = transfer.assets.iter().all(|a| saved.contains_key(&key(a)))
                        || cx
                            .prompt(
                                PromptLevel::Info,
                                &format!(
                                    "Import from {} into {}?",
                                    panel.session.panel.origin().ascii_serialization(),
                                    project.display()
                                ),
                                Some(&summary),
                                &["Import", "Cancel"],
                            )
                            .await
                            .ok()
                            == Some(0);
                    let same = this
                        .update_in(cx, |pane, _, _| {
                            pane.schematic_root_path().as_ref() == Some(&origin)
                                && pane.mode() == EditorMode::Schematic
                        })
                        .unwrap_or(false);
                    let result = if accepted && same {
                        let dir = project.clone();
                        let (back, result) = executor
                            .spawn(async move {
                                let result = save(&dir, &transfer, &mut saved);
                                (saved, result)
                            })
                            .await;
                        saved = back;
                        result
                    } else {
                        Err("Import cancelled".into())
                    };
                    let answer = this
                        .update_in(cx, |pane, _, cx| {
                            let answer = result.and_then(|symbol| {
                                if pane.schematic_root_path().as_ref() != Some(&origin) {
                                    return Err("The active schematic changed".into());
                                }
                                pane.accept_remote_symbol(symbol, place, cx)?;
                                pane.message = Some(format!(
                                    "Imported into {}",
                                    project.join("RemoteLibrary").display()
                                ));
                                Ok(())
                            });
                            pane.say(answer.clone());
                            cx.notify();
                            answer
                        })
                        .map_err(|e| e.to_string())?;
                    panel = executor
                        .spawn(async move {
                            panel.complete(answer)?;
                            Ok::<Panel, String>(panel)
                        })
                        .await?;
                }
            }
            .await;
            let _ = this.update_in(cx, |pane, _, cx| {
                pane.say(run);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn remote_symbols_invalid_second_table_leaves_no_partial_import() {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path();
        let invalid = b"(sym_lib_table (lib (name bad)))";
        fs::write(dir.join(lib_tables::SYM), invalid).unwrap();
        let transfer = Transfer {
            library: "Passives".into(),
            place: false,
            assets: vec![
                Asset {
                    kind: "symbol".into(),
                    name: "R".into(),
                    bytes: br#"(kicad_symbol_lib (symbol "R"))"#.to_vec(),
                },
                Asset {
                    kind: "footprint".into(),
                    name: "F".into(),
                    bytes: br#"(footprint "F")"#.to_vec(),
                },
            ],
        };
        let mut saved = Saved::new();
        assert!(save(dir, &transfer, &mut saved).is_err());
        assert!(saved.is_empty());
        assert!(!dir.join(lib_tables::FP).exists());
        assert_eq!(fs::read(dir.join(lib_tables::SYM)).unwrap(), invalid);
        assert_eq!(fs::read_dir(dir.join("RemoteLibrary")).unwrap().count(), 0);
    }
    #[test]
    fn remote_symbols_keep_existing_libraries_and_reuse_exact_downloads() {
        let project = tempfile::tempdir().unwrap();
        let dir = project.path();
        lib_tables::register_library(
            &dir.join(lib_tables::SYM),
            "remote_Passives",
            "existing.kicad_sym",
            "KiCad",
        )
        .unwrap();
        let mut saved = Saved::new();
        let transfer = Transfer {
            library: "Passives".into(),
            place: true,
            assets: vec![
                Asset {
                    kind: "symbol".into(),
                    name: "R".into(),
                    bytes: br#"(kicad_symbol_lib (version 20261130) (symbol "R"))"#.to_vec(),
                },
                Asset {
                    kind: "footprint".into(),
                    name: "F".into(),
                    bytes: br#"(footprint "F" (layer "F.Cu"))"#.to_vec(),
                },
            ],
        };
        for _ in 0..2 {
            assert_eq!(
                save(dir, &transfer, &mut saved).unwrap().unwrap(),
                "remote_Passives_2:R"
            );
        }
        let table = fs::read_to_string(dir.join(lib_tables::SYM)).unwrap();
        assert!(table.contains("existing.kicad_sym"));
        assert_eq!(sexpr::parse(&table).unwrap().all("lib").count(), 2);
        let library = fs::read_to_string(
            dir.join("RemoteLibrary/remote_Passives_2/remote_Passives_2.kicad_sym"),
        )
        .unwrap();
        assert!(library.contains("remote_Passives_2:F"));
        assert!(lib_tables::has_nickname(&dir.join(lib_tables::FP), "remote_Passives_2").unwrap());
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires a display, the KiCad WebView sample provider, backplane-browser and the native library"]
fn remote_symbols_window() {
    crate::window_test::on_main(|| {
        use super::*;
        use gpui::{AppContext, Application, WindowOptions};
        use std::{
            cell::{Cell, RefCell},
            rc::Rc,
        };
        struct Shows(Entity<KicadBloodPane>);
        impl Render for Shows {
            fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
                div().size_full().child(self.0.clone())
            }
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let from =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
        for f in ["carrier.kicad_pro", "carrier.kicad_sch"] {
            fs::copy(from.join(f), dir.join(f)).unwrap();
        }
        let done = Rc::new(Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx|{
            let made=Rc::new(RefCell::new(None));
            let keep=made.clone();
            let path=dir.join("carrier.kicad_sch");
            cx.open_window(WindowOptions::default(),|window,cx|{
                let pane=cx.new(|cx|KicadBloodPane::new(Options{started: Instant::now(),path:Some(path),socket:None,timings:false},window,cx));
                keep.replace(Some(pane.clone()));
                cx.new(|_|Shows(pane))
            }).unwrap();
            let pane=made.take().unwrap();
            cx.spawn(async move |cx|{
                for _ in 0..200 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if pane.update(cx,|p,_|p.sheets.contains_key(&EditorMode::Schematic)&&p.loading.is_none()).unwrap(){break}
                }
                let client=pane.update(cx,|p,_|p.client()).unwrap();
                let answer=cx.background_executor().spawn(async move{
                    client.call(IpcCommand::Raw{cmd:"action.run".into(),params:json!({"action":"eeschema.RemoteSymbols.showPanel","frame":2})},Duration::from_secs(9))
                }).await.unwrap();
                assert_eq!(answer["status"],0,"{answer}");
                pane.update(cx,|p,_|assert!(matches!(p.prompt.take().unwrap().ask,Ask::RemoteProvider))).unwrap();
                let id=cx.background_executor().spawn(async move{provider::sample_import(&dir)}).await;
                assert_eq!(id,"remote_Passives:R");
                pane.update(cx,|p,cx|{
                    p.accept_remote_symbol(Some(id.clone()),true,cx).unwrap();
                    assert!(matches!(p.sheet().unwrap().tools.mode(),Mode::PlaceSymbol(name) if name==&id));
                }).unwrap();
                ended.set(true);
                cx.update(crate::window_test::finish).unwrap();
            }).detach();
        });
        assert!(done.get());
    });
}
