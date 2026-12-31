//! Import Non-KiCad Project: the files of another program, then what is in them and which layer goes
//! where, then a new KiCad project in a folder of its own. `blood-kicad-cli` reads and writes all of
//! it, by itself; what it cannot read yet is refused.
use super::{board_setup::{Clip, TextBox}, multiboard::require_blood_cli, multiboard_view::typed, older_version::{apply_ime_commit, documents, folder, write_report}};
use crate::{nng::progress::{Job, Stop, output}, theme::Theme, ui::icons::{Icon, icon, icon_button}};
use gpui::{
    App, ClipboardItem, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, PathPromptOptions, Render, SharedString, Stateful,
    Window, div, prelude::*, px,
};
use serde_json::Value;
use std::{ffi::OsString, path::{Component, Path, PathBuf}, process::Command, rc::Rc};

/// A board's file and the schematic's that belongs to it, by extension.
const PAIRS: [(&str, &str); 7] = [("brd", "sch"), ("pcb", "sch"), ("cpa", "csa"), ("dip", "dch"), ("pcbdoc", "schdoc"), ("cspcbdoc", "schdoc"), ("cmpcbdoc", "schdoc")];

fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}
fn name(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}
/// The file at `path`, however its name is capitalised (preserving the actual on-disk casing on
/// case-insensitive filesystems such as macOS APFS and Windows NTFS).
fn as_written(path: &Path) -> Option<PathBuf> {
    let wanted = name(path);
    let wanted_lower = wanted.to_lowercase();
    if let Some(parent) = path.parent()
        && let Ok(entries) = std::fs::read_dir(parent)
    {
        let mut ci_match = None;
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let n = name(&p);
            if n == wanted {
                return Some(p);
            }
            if ci_match.is_none() && n.to_lowercase() == wanted_lower {
                ci_match = Some(p);
            }
        }
        if ci_match.is_some() {
            return ci_match;
        }
    }
    path.is_file().then(|| path.to_owned())
}
/// What is imported when the person chooses `file`: an Altium project stands for its board and all its
/// sheets, and a board brings the schematic of the same name along, as in KiCad.
fn with_companions(file: &Path) -> Vec<PathBuf> {
    let ext = extension(file);
    if ext == "prjpcb" {
        let listed = altium_documents(file);
        // One that lists nothing goes by its name.
        let same = || ["PcbDoc", "SchDoc"].iter().filter_map(|e| as_written(&file.with_extension(e))).collect::<Vec<_>>();
        let found = if listed.is_empty() { same() } else { listed };
        if !found.is_empty() {
            return found;
        }
    }
    let other = PAIRS.iter().filter_map(|(b, s)| if ext == *b { Some(*s) } else if ext == *s { Some(*b) } else { None });
    let other = other.filter_map(|e| as_written(&file.with_extension(e))).next();
    let mut all = vec![file.to_owned()];
    all.extend(other);
    all
}
/// The files that the sheet symbols of an Altium schematic name, as seen from its folder. The records
/// are lines, or end in a zero byte; one symbol can name several files, with or without extension.
fn sheets_in(schematic: &[u8]) -> Vec<String> {
    let mut found = vec![];
    for record in schematic.split(|b| matches!(b, 0 | b'\n' | b'\r')) {
        let record = String::from_utf8_lossy(record);
        let field = |key: &str| record.split('|').filter_map(|f| f.split_once('=')).find(|f| f.0.eq_ignore_ascii_case(key)).map(|f| f.1);
        if field("RECORD") != Some("33") {
            continue;
        }
        let files = field("%UTF8%TEXT").or_else(|| field("TEXT")).unwrap_or_default();
        for file in files.split(';').map(|f| f.trim().replace('\\', "/")).filter(|f| !f.is_empty()) {
            found.push(if Path::new(&file).extension().is_some() { file } else { file + ".SchDoc" });
        }
    }
    found
}
fn real(path: PathBuf) -> PathBuf {
    path.canonicalize().unwrap_or(path)
}
/// The path without `.` and `..`, so that the same file is written one way and sorts where it is.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if matches!(out.components().next_back(), Some(Component::Normal(_))) => _ = out.pop(),
            part => out.push(part),
        }
    }
    out
}
/// What an Altium project lists and is there.
fn altium_listed(project: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read(project) else { return vec![] };
    let base = project.parent().unwrap_or(Path::new(""));
    let mut found: Vec<PathBuf> = vec![];
    for path in String::from_utf8_lossy(&text).lines().filter_map(|l| l.trim().strip_prefix("DocumentPath=")) {
        let file = as_written(&tidy(&base.join(path.replace('\\', "/"))));
        found.extend(file.filter(|f| !found.contains(f)));
    }
    found
}
/// The files that sheet symbols in `sheet` name: where they are, seen from its folder, or the name of
/// one that is not there.
fn altium_inside(sheet: &Path) -> Vec<Result<PathBuf, String>> {
    let from = sheet.parent().unwrap_or(Path::new(""));
    let files = sheets_in(&std::fs::read(sheet).unwrap_or_default());
    files.into_iter().map(|f| as_written(&from.join(&f)).map(real).ok_or_else(|| name(Path::new(&f)).to_lowercase())).collect()
}
fn is_sheet(file: &PathBuf) -> bool {
    extension(file) == "schdoc"
}
/// The sheets by their whole paths, as KiCad's editor hands them over: names and page numbers follow this
/// order. The other files stay ahead of them.
fn in_order(files: &mut [PathBuf]) {
    files.sort_by_cached_key(|f| is_sheet(f).then(|| f.to_string_lossy().into_owned()));
}
/// The sheets of `files` in the order in which the import looks for one by its name alone. As in KiCad they
/// go by their numbers as text: the eleventh comes before the third.
fn searched(files: &[PathBuf]) -> Vec<&PathBuf> {
    let mut all: Vec<_> = files.iter().filter(|f| is_sheet(f)).enumerate().map(|(i, f)| (i.to_string(), f)).collect();
    all.sort_by(|a, b| a.0.cmp(&b.0));
    all.into_iter().map(|a| a.1).collect()
}
/// The boards and the sheets that an Altium project lists.
fn altium_documents(project: &Path) -> Vec<PathBuf> {
    let mut found = altium_listed(project);
    found.retain(|f| is_sheet(f) || extension(f).ends_with("pcbdoc"));
    in_order(&mut found);
    found
}
/// `files` without the Altium sheets that another one brings along. A sheet that is named only without its
/// folder stays; the import puts it in its place.
fn tops(files: &[PathBuf]) -> Vec<PathBuf> {
    let sheets: Vec<_> = files.iter().filter(|f| is_sheet(f)).map(|p| (p, real(p.clone()))).collect();
    let inside: Vec<Vec<usize>> = sheets.iter().map(|(p, _)| altium_inside(p).into_iter().flatten().filter_map(|f| sheets.iter().position(|s| s.1 == f)).collect()).collect();
    let (mut top, mut seen) = (vec![false; sheets.len()], vec![false; sheets.len()]);
    let named = |i: usize| inside.iter().enumerate().any(|(other, all)| other != i && all.contains(&i));
    let mut start = |i: usize| {
        let mut next = if seen[i] { vec![] } else { top[i] = true; vec![i] };
        while let Some(i) = next.pop() {
            if !std::mem::replace(&mut seen[i], true) { next.extend(&inside[i]) }
        }
    };
    (0..sheets.len()).filter(|i| !named(*i)).for_each(&mut start);
    // Of sheets that contain each other, the first.
    (0..sheets.len()).for_each(start);
    let tops = sheets.iter().zip(top).filter(|(_, top)| *top).map(|((p, _), _)| (*p).clone());
    files.iter().filter(|f| !is_sheet(f)).cloned().chain(tops).collect()
}
/// An Altium project that was chosen, and what it lists.
#[derive(Clone, Debug, PartialEq)]
struct Project {
    file: PathBuf,
    listed: Vec<PathBuf>,
}
/// The project whose parameters and variants the sheets among `files` get. The import knows one.
fn altium_project<'a>(files: &[PathBuf], projects: &'a [Project]) -> Result<Option<&'a Path>, String> {
    let mut of = projects.iter().filter(|p| files.iter().any(|f| is_sheet(f) && p.listed.contains(f))).map(|p| p.file.as_path());
    match (of.next(), of.next()) {
        (Some(one), Some(other)) => Err(format!("{} and {} are two projects. Leave out one of them and import it by itself", one.display(), other.display())),
        (one, _) => Ok(one),
    }
}
/// `files` after the other sheets that they need and that are not where their sheet symbols say. The
/// import takes the first of that name that it comes to. `listed` has what each Altium project lists: a sheet's own
/// project counts, and then the files that are of none.
fn with_elsewhere(files: &[PathBuf], listed: &[Vec<PathBuf>]) -> Result<Vec<PathBuf>, String> {
    let (mut next, mut seen, mut found, mut picked) = (files.iter().filter(|f| extension(f) == "schdoc").cloned().collect::<Vec<_>>(), vec![], vec![], vec![]);
    let called = |f: &PathBuf, wanted: &str| name(f).to_lowercase() == wanted;
    // Of several with one name a project means the one that the import of all of it takes.
    let listed: Vec<Vec<PathBuf>> = listed.iter().map(|all| {
        let mut all = all.clone();
        in_order(&mut all);
        searched(&all).into_iter().cloned().collect()
    }).collect();
    while let Some(sheet) = next.pop() {
        let sheet = real(sheet);
        if seen.contains(&sheet) {
            continue;
        }
        let own = listed.iter().filter(|all| all.iter().any(|f| real(f.clone()) == sheet)).collect::<Vec<_>>();
        for inside in altium_inside(&sheet) {
            match inside {
                Ok(file) => next.push(file),
                Err(wanted) => {
                    // Projects that share the sheet can each mean another one, or have none.
                    let loose = files.iter().find(|f| called(f, &wanted) && !listed.iter().any(|all| all.contains(f)));
                    let mut meant: Vec<_> = own.iter().map(|all| all.iter().find(|f| called(f, &wanted)).or(loose)).collect();
                    if own.is_empty() { meant.push(loose) }
                    for file in meant.iter().copied().flatten() {
                        let there = |all: &[PathBuf]| all.iter().any(|f| real(f.clone()) == real(file.clone()));
                        if !there(files) && !there(&found) { found.push(file.clone()) }
                        next.push(file.clone());
                    }
                    picked.extend(meant.into_iter().map(|file| (sheet.clone(), wanted.clone(), file.cloned())));
                }
            }
        }
        seen.push(sheet);
    }
    found.extend(files.iter().cloned());
    if !listed.is_empty() { in_order(&mut found) }
    let mistaken = picked.iter().find_map(|(sheet, wanted, file)| Some((sheet, wanted, file, searched(&found).into_iter().find(|f| called(f, wanted)).filter(|f| Some(real((*f).clone())) != file.clone().map(real))?)));
    match mistaken {
        Some((sheet, wanted, file, other)) => {
            let needs = file.as_ref().map_or(format!("{wanted}, which is not there,"), |f| f.display().to_string());
            Err(format!("{} needs {needs} but would get {}. Import these projects one by one", name(sheet), other.display()))
        }
        None => Ok(found),
    }
}

/// What a file turned out to be.
#[derive(Clone, Debug, PartialEq)]
struct Found {
    file: PathBuf,
    board: bool,
    /// The program, and what there is of everything.
    about: String,
}
/// A layer of the board, where it goes by itself, and where the person wants it.
#[derive(Clone, Debug, PartialEq)]
struct Layer {
    name: String,
    own: Option<String>,
    to: Option<String>,
}
#[derive(Clone, Debug, Default, PartialEq)]
struct Look {
    found: Vec<Found>,
    layers: Vec<Layer>,
    notes: Vec<String>,
}
impl Look {
    /// Reads KiCad's import report.
    fn add(&mut self, file: &Path, board: bool, report: &Value) {
        let kinds: &[(&str, &str, &str)] = if board {
            &[("footprints", "footprint", "footprints"), ("tracks", "track", "tracks"), ("vias", "via", "vias"), ("zones", "zone", "zones")]
        } else {
            &[("sheets", "sheet", "sheets"), ("symbols", "symbol", "symbols")]
        };
        let counts = kinds.iter().filter_map(|(key, one, many)| report["statistics"][key].as_u64().map(|n| format!("{n} {}", if n == 1 { one } else { many })));
        let counts = counts.collect::<Vec<_>>().join(", ");
        let about = format!("{} {}: {counts}", report["source_format"].as_str().unwrap_or("Unknown"), if board { "board" } else { "schematic" });
        self.found.push(Found { file: file.to_owned(), board, about });
        for key in ["errors", "warnings"] {
            self.notes.extend(report[key].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned));
        }
        for (layer, at) in report["layer_mapping"].as_object().into_iter().flatten() {
            if !self.layers.iter().any(|l| l.name == *layer) {
                let own = at["kicad_layer"].as_str().filter(|l| *l != "UNDEFINED").map(str::to_owned);
                self.layers.push(Layer { name: layer.clone(), own, to: None });
            }
        }
        // The ones that go somewhere first.
        self.layers.sort_by_key(|l| l.own.is_none());
    }
    /// One schematic, with the sheets in it. Only Altium's can be several.
    fn fits(&self) -> Result<(), String> {
        let count = |board| self.found.iter().filter(|f| f.board == board).count();
        let one_too_many = |what: &str| Err(format!("A project gets one {what} here. Go back and leave only one"));
        match (count(true), count(false)) {
            (2.., _) => one_too_many("board"),
            (_, 2..) if !self.found.iter().all(|f| extension(&f.file) == if f.board { "pcbdoc" } else { "schdoc" }) => Err("Only one of these schematics can be imported, with the sheets in it. Go back and leave out the others".into()),
            _ => Ok(()),
        }
    }
    /// The file for `--layer-map`.
    fn map(&self) -> Option<Value> {
        let map: serde_json::Map<_, _> = self.layers.iter().filter_map(|l| Some((l.name.clone(), l.to.clone()?.into()))).collect();
        (!map.is_empty()).then(|| map.into())
    }
}

/// The program's own lines, without what every import says.
fn remarks(said: &str) -> Vec<String> {
    let usual = ["Importing '", "Successfully saved", "Created project", "Setting schematic symbol", "No PCB importer recognizes", "No schematic importer recognizes"];
    let mut all: Vec<String> = vec![];
    for line in said.lines().map(str::trim).filter(|l| !l.is_empty() && !usual.iter().any(|u| l.starts_with(u))) {
        if !all.iter().any(|a| a == line) { all.push(line.to_owned()) }
    }
    all
}
fn why(said: &str, files: &str) -> String {
    match remarks(said).pop() {
        Some(l) if l.contains("unsupported command or options") => format!("{files} has something in it that cannot be imported here yet"),
        Some(l) if l.starts_with("No board or schematic importer") => format!("{files} is of no program that can be imported"),
        Some(l) => l.trim_start_matches("error: ").to_owned(),
        None => format!("{files} is of no program that can be imported"),
    }
}
/// The layers that cannot go where the person put them; the import puts them elsewhere then. Which
/// can go where is each format's own matter, so it only shows here.
fn refused(said: &str) -> Option<String> {
    let entries = said.lines().filter_map(|l| l.trim().strip_prefix("Layer map entry ")?.split_once(" is not ").map(|(entry, _)| entry.replacen(" -> ", " to ", 1)));
    let mut entries: Vec<_> = entries.collect();
    entries.dedup();
    (!entries.is_empty()).then(|| format!("Not possible in this format: {}. Choose another layer, or as proposed", entries.join(", ")))
}
/// What it said, and whether it went well. It never hands the work to another KiCad.
fn run(cli: &Path, args: Vec<OsString>, stop: &Stop) -> Result<(bool, String), String> {
    let mut run = Command::new(cli);
    run.args(args).env("BLOOD_KICAD_NO_BRIDGE", "1");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        run.creation_flags(0x0800_0000);
    }
    let out = output(&mut run, stop)?;
    Ok((out.status.success(), [out.stdout, out.stderr].map(|b| String::from_utf8_lossy(&b).into_owned()).join("\n")))
}
/// Takes file `i` away, and with the last file of a project what that listed.
fn drop_file(files: &mut Vec<PathBuf>, projects: &mut Vec<Project>, i: usize) {
    files.remove(i);
    projects.retain(|p| p.listed.iter().any(|f| files.contains(f)));
}
/// Takes a project away with its files, but for those that another one lists too.
fn drop_project(files: &mut Vec<PathBuf>, projects: &mut Vec<Project>, i: usize) {
    let gone = projects.remove(i);
    files.retain(|f| !gone.listed.contains(f) || projects.iter().any(|p| p.listed.contains(f)));
}
/// Whether `note` misses a sheet that the import of `all` files together finds.
fn comes_along(note: &str, all: &[PathBuf]) -> bool {
    let Some((file, _)) = note.strip_prefix("The file ").and_then(|n| n.split_once(" of sheet ")).filter(|_| note.contains(" was not found")) else { return false };
    let wanted = name(Path::new(&file.replace('\\', "/"))).to_lowercase();
    let mut there = all.iter().filter(|f| extension(f) == "schdoc").map(|f| name(f).to_lowercase());
    there.any(|f| f == wanted || f.strip_suffix(".schdoc") == Some(&wanted))
}
/// Imports each file to a place that goes away again, to see what is in it. Altium sheets come with those they
/// are in.
fn look(cli: &Path, files: &[PathBuf], all_files: &[PathBuf], job: &Job) -> Result<Look, String> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let mut all = Look::default();
    let files = tops(files);
    for (i, file) in files.iter().enumerate() {
        job.update(i as f64 / files.len() as f64, &name(file));
        let (mut known, mut said) = (false, String::new());
        for (board, kind) in [(true, "pcb"), (false, "sch")] {
            let (report, to) = (dir.path().join(format!("{i}{kind}.json")), dir.path().join(format!("{i}{kind}")).join(format!("a.kicad_{kind}")));
            std::fs::create_dir_all(to.parent().unwrap_or(dir.path())).map_err(|e| e.to_string())?;
            let args = [kind.into(), "import".into(), "--report-format".into(), "json".into(), "--report-file".into(), report.clone().into(), "-o".into(), to.into(), file.clone().into()];
            let (good, words) = run(cli, args.into(), &job.stop())?;
            if good {
                let text = std::fs::read(&report).map_err(|e| format!("Cannot read the report: {e}"))?;
                all.add(file, board, &serde_json::from_slice(&text).map_err(|e| format!("Cannot read the report: {e}"))?);
                all.notes.extend(remarks(&words));
                known = true;
            }
            said.push_str(&words);
        }
        if !known {
            return Err(why(&said, &name(file)));
        }
    }
    let mut seen = std::collections::HashSet::new();
    // About places that are gone, or that the import of the whole project does better.
    all.notes.retain(|n| !n.contains("Use 'kicad-cli import'") && !comes_along(n, all_files) && seen.insert(n.clone()));
    Ok(all)
}
/// Nothing that is there already is written into.
fn free(to: &Path) -> Result<(), String> {
    match to.symlink_metadata() {
        Err(_) => Ok(()),
        Ok(m) if m.is_dir() && std::fs::read_dir(to).is_ok_and(|mut d| d.next().is_none()) => Ok(()),
        Ok(_) => Err(format!("{} is there already. Choose another folder", to.display())),
    }
}
/// The path that was typed or `picked`. There is no project yet that `${KIPRJMOD}` could stand for.
fn place(text: &str, picked: Option<&Path>) -> Result<PathBuf, String> {
    if text.contains("${KIPRJMOD}") && picked.is_none_or(|p| p.to_string_lossy() != text) {
        return Err("${KIPRJMOD} stands for no folder here. Give the whole path".into());
    }
    folder(text, picked, Path::new(""), |v| std::env::var(v).ok())
}
/// Runs `make`, which wants the folder `parent`. The folders that this made go again when it fails.
fn within<T>(parent: &Path, make: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    let (mut new, mut made) = (vec![], Ok(()));
    // One by one, as what is there already, by whatever way it is named, is not ours to remove.
    for folder in parent.ancestors().collect::<Vec<_>>().into_iter().rev().filter(|p| !p.as_os_str().is_empty()) {
        match std::fs::create_dir(folder) {
            Ok(()) => new.push(folder),
            Err(_) if folder.is_dir() => {}
            Err(e) => {
                made = Err(format!("Cannot make {}: {e}", folder.display()));
                break;
            }
        }
    }
    let made = made.and_then(|_| make());
    if made.is_err() {
        // Only empty ones can be removed this way.
        new.iter().rev().for_each(|p| _ = std::fs::remove_dir(p));
    }
    made
}
/// Makes the project beside `to` first, so that it is there as a whole or not at all.
fn import(cli: &Path, files: &[PathBuf], project: Option<&Path>, look: &Look, to: &Path, job: &Job) -> Result<(PathBuf, Vec<String>), String> {
    free(to)?;
    let parent = to.parent().ok_or("Choose a folder")?;
    within(parent, || import_in(parent, cli, files, project, look, to, job))
}
fn import_in(parent: &Path, cli: &Path, files: &[PathBuf], altium: Option<&Path>, look: &Look, to: &Path, job: &Job) -> Result<(PathBuf, Vec<String>), String> {
    let stem = name(to);
    let dir = tempfile::Builder::new().prefix(".import-").tempdir_in(parent).map_err(|e| format!("Cannot write into {}: {e}", parent.display()))?;
    let made = dir.path().join("made");
    std::fs::create_dir(&made).map_err(|e| e.to_string())?;
    let mut args: Vec<OsString> = vec!["import".into(), "-o".into(), made.join(&stem).into()];
    if let Some(map) = look.map() {
        let file = dir.path().join("layers.json");
        std::fs::write(&file, map.to_string()).map_err(|e| e.to_string())?;
        args.extend(["--layer-map".into(), file.into()]);
    }
    if let Some(project) = altium {
        args.extend(["--altium-project".into(), project.into()]);
    }
    args.extend(files.iter().map(|f| f.clone().into()));
    job.update(-1., &stem);
    let (good, said) = run(cli, args, &job.stop())?;
    let project = format!("{stem}.kicad_pro");
    if !good || !made.join(&project).is_file() {
        return Err(why(&said, "The project"));
    }
    if let Some(no) = refused(&said) {
        return Err(no);
    }
    if !job.keep() {
        return Err(crate::nng::progress::STOPPED.into());
    }
    free(to)?;
    // An empty folder is in the way of the new one on Windows.
    let _ = std::fs::remove_dir(to);
    std::fs::rename(&made, to).map_err(|e| format!("Cannot write {}: {e}", to.display()))?;
    Ok((to.join(project), remarks(&said)))
}

/// Where a layer can go.
fn kicad_layers() -> Vec<String> {
    let inner = (1..=30).map(|n| format!("In{n}.Cu"));
    let drawn = ["F.SilkS", "B.SilkS", "F.Mask", "B.Mask", "F.Paste", "B.Paste", "F.Adhes", "B.Adhes", "F.CrtYd", "B.CrtYd", "F.Fab", "B.Fab", "Edge.Cuts", "Margin", "Dwgs.User", "Cmts.User", "Eco1.User", "Eco2.User"];
    let user = (1..=9).map(|n| format!("User.{n}"));
    ["F.Cu", "B.Cu"].map(str::to_owned).into_iter().chain(drawn.map(str::to_owned)).chain(user).chain(inner).collect()
}

/// What came of it when the person may have cancelled: nothing is shown of the files then, but a
/// project that was there already is told of.
fn in_time(cancelled: bool, done: Result<Step, String>) -> Result<Step, String> {
    match done {
        Ok(Step::Done(..)) => done,
        _ if cancelled => Err(crate::nng::progress::STOPPED.into()),
        _ => done,
    }
}

enum Step {
    Choose,
    Look(Look),
    Done(PathBuf, Vec<String>),
}
#[derive(Clone, Copy, PartialEq)]
enum Field {
    File,
    Folder,
}

pub enum Event {
    Close,
    /// The project is there and wanted.
    Open(PathBuf),
}

pub struct ImportProject {
    files: Vec<PathBuf>,
    /// The Altium projects chosen, for what they say of their sheets and for sheets that others name without
    /// their folder.
    projects: Vec<Project>,
    file: TextBox,
    folder: TextBox,
    picked: Option<PathBuf>,
    field: Field,
    step: Step,
    /// The layer whose place is being chosen.
    layer: usize,
    scroll: gpui::ScrollHandle,
    stop: Option<Stop>,
    begin: Rc<dyn Fn(&str, &mut App) -> Option<Job>>,
    message: Option<(bool, String)>,
    theme: Theme,
    focus: FocusHandle,
    ime_marked_utf16: usize,
}
impl EventEmitter<Event> for ImportProject {}
impl Focusable for ImportProject {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}
/// Closed in whatever way, it goes on with nothing.
impl Drop for ImportProject {
    fn drop(&mut self) {
        self.stop.iter().for_each(Stop::ask);
    }
}

impl ImportProject {
    /// `begin` tells the hosts of a job.
    pub fn new(theme: Theme, begin: Rc<dyn Fn(&str, &mut App) -> Option<Job>>, cx: &mut Context<Self>) -> Self {
        Self {
            files: vec![], projects: vec![], file: TextBox::default(), folder: TextBox::line(documents().to_string_lossy().into_owned()), picked: None, field: Field::File, step: Step::Choose, layer: 0, scroll: gpui::ScrollHandle::new(),
            stop: None, begin, message: require_blood_cli().err().map(|e| (true, e)), theme, focus: cx.focus_handle(), ime_marked_utf16: 0,
        }
    }
    pub fn set_theme(&mut self, theme: Theme, cx: &mut Context<Self>) {
        self.theme = theme;
        cx.notify();
    }
    /// The project that was made here.
    pub fn made(&self) -> Option<&Path> {
        if let Step::Done(project, _) = &self.step { Some(project) } else { None }
    }
    /// `project` is there but cannot be opened yet, as the board that is open has changes.
    pub fn wait_for_save(&mut self, project: &Path, cx: &mut Context<Self>) {
        if self.made().is_none() { self.step = Step::Done(project.to_owned(), vec![]) }
        self.message = Some((true, "The open board has unsaved changes. Close this, save the board, then open the new project".into()));
        cx.notify();
    }
    fn busy(&self) -> bool {
        self.stop.is_some()
    }
    fn typing(&self) -> bool {
        matches!(self.step, Step::Choose) && !self.busy()
    }
    fn text(&mut self) -> &mut TextBox {
        if self.field == Field::File { &mut self.file } else { &mut self.folder }
    }
    fn add(&mut self, files: Vec<PathBuf>) {
        for chosen in files {
            let with = with_companions(&chosen);
            if extension(&chosen) == "prjpcb" && !self.projects.iter().any(|p| real(p.file.clone()) == real(chosen.clone())) {
                // One that lists nothing has the files of its name.
                let listed = altium_listed(&chosen);
                self.projects.push(Project { listed: if listed.is_empty() { with.clone() } else { listed }, file: chosen });
            }
            for file in with {
                if !self.files.contains(&file) { self.files.push(file) }
            }
        }
        self.message = None;
    }
    /// The typed file joins the others.
    fn add_typed(&mut self) -> Result<(), String> {
        if self.file.text.trim().is_empty() {
            return Ok(());
        }
        let file = place(&self.file.text, None)?;
        if !file.is_file() {
            return Err(format!("{} is no file", file.display()));
        }
        self.add(vec![file]);
        self.file = TextBox::default();
        Ok(())
    }
    fn place(&self) -> Result<PathBuf, String> {
        let first = self.files.first();
        let project = self.projects.iter().find(|p| first.is_some_and(|f| p.listed.contains(f))).map(|p| &p.file);
        let stem = project.or(first).and_then(|f| f.file_stem()).ok_or("Add the files of the other program")?;
        Ok(place(&self.folder.text, self.picked.as_deref())?.join(stem))
    }
    fn cancel(&mut self, cx: &mut Context<Self>) {
        // The worker's answer tells whether that was in time.
        self.stop.iter().for_each(Stop::ask);
        cx.notify();
    }
    /// Continue, Import, Open.
    fn go(&mut self, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        cx.notify();
        if let Step::Done(project, _) = &self.step {
            return cx.emit(Event::Open(project.clone()));
        }
        if let Err(e) = if matches!(self.step, Step::Choose) { self.add_typed() } else { Ok(()) } {
            return self.message = Some((true, e));
        }
        let altium = match altium_project(&self.files, &self.projects) {
            Ok(p) => p.map(Path::to_owned),
            Err(e) => return self.message = Some((true, e)),
        };
        let ready = self.place().and_then(|to| free(&to).map(|_| to)).and_then(|to| Ok((to, require_blood_cli()?)));
        let (to, cli) = match ready {
            Ok(r) => r,
            Err(e) => return self.message = Some((true, e)),
        };
        let agreed = match &self.step {
            Step::Look(l) if l.fits().is_err() => return,
            Step::Look(l) => Some(l.clone()),
            _ => None,
        };
        let begin = self.begin.clone();
        let Some(job) = begin("Import Non-KiCad Project", cx) else { return };
        self.message = None;
        self.stop = Some(job.stop());
        let (files, listed) = (self.files.clone(), self.projects.iter().map(|p| p.listed.clone()).collect::<Vec<_>>());
        let work = cx.background_executor().spawn(async move {
            let all = with_elsewhere(&files, &listed)?;
            Ok::<_, String>(match agreed {
                None => {
                    let look = look(&cli, &files, &all, &job)?;
                    Step::Look(look)
                }
                Some(l) => {
                    let (project, said) = import(&cli, &all, altium.as_deref(), &l, &to, &job)?;
                    Step::Done(project, said)
                }
            })
        });
        cx.spawn(async move |this, cx| {
            let done = work.await;
            let _ = this.update(cx, |this, cx| {
                let asked = this.stop.take().is_some_and(|s| s.asked());
                match in_time(asked, done) {
                    Err(e) => this.message = Some((e != crate::nng::progress::STOPPED, e)),
                    // Nothing to tell of.
                    Ok(Step::Done(project, said)) if said.is_empty() && !asked => return cx.emit(Event::Open(project)),
                    Ok(step) => {
                        this.layer = 0;
                        this.message = if let Step::Look(l) = &step { l.fits().err().map(|e| (true, e)) } else { None };
                        this.step = step;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn back(&mut self, cx: &mut Context<Self>) {
        self.message = None;
        self.step = Step::Choose;
        cx.notify();
    }
    fn browse(&mut self, field: Field, window: &mut Window, cx: &mut Context<Self>) {
        let files = field == Field::File;
        self.field = field;
        let answer = cx.prompt_for_paths(PathPromptOptions { files, directories: !files, multiple: files, prompt: Some(if files { "Add" } else { "Choose folder" }.into()) });
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                match answer {
                    _ if !this.typing() => {}
                    Ok(Ok(Some(paths))) if files => this.add(paths),
                    Ok(Ok(Some(paths))) => if let Some(p) = paths.first() {
                        this.folder = TextBox::line(p.to_string_lossy().into_owned());
                        this.picked = Some(p.clone());
                        this.message = None;
                    },
                    Ok(Ok(None)) => {}
                    _ => this.message = Some((true, "No file chooser is available. Type the path".into())),
                }
                cx.notify();
            });
        })
        .detach();
    }
    fn save_report(&mut self, cx: &mut Context<Self>) {
        let preview;
        let (project, said, heading) = match &self.step {
            Step::Done(project, said) => (project.as_path(), said, "Imported to"),
            Step::Look(look) => {
                let Ok(to) = self.place() else { return };
                preview = (to, look.found.iter().map(|f| format!("{}  {}", f.file.display(), f.about))
                    .chain(look.notes.iter().cloned()).collect::<Vec<_>>());
                (preview.0.as_path(), &preview.1, "Import preview for")
            }
            _ => return,
        };
        let text = format!("{heading} {}\nfrom {}\n\n{}\n", project.display(), self.files.iter().map(|f| f.display().to_string()).collect::<Vec<_>>().join("\n     "), said.join("\n"));
        let answer = cx.prompt_for_new_path(project.parent().unwrap_or(Path::new("")), Some("import-report.txt"));
        cx.spawn(async move |this, cx| {
            let answer = answer.await;
            let _ = this.update(cx, |this, cx| {
                this.message = match answer {
                    Ok(Ok(Some(p))) => Some(match write_report(&p, &text) {
                        Ok(()) => (false, format!("Report saved to {}", p.display())),
                        Err(e) => (true, e),
                    }),
                    Ok(Ok(None)) => return,
                    _ => Some((true, "No file chooser is available".into())),
                };
                cx.notify();
            });
        })
        .detach();
    }
    fn send(&mut self, to: Option<String>, cx: &mut Context<Self>) {
        let at = self.layer;
        if let Step::Look(look) = &mut self.step && let Some(layer) = look.layers.get_mut(at) {
            layer.to = to.filter(|to| layer.own.as_ref() != Some(to));
        }
        cx.notify();
    }
    fn key(&mut self, e: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        cx.notify();
        let k = &e.keystroke;
        let cmd = k.modifiers.secondary();
        let layers = if let Step::Look(l) = &self.step { l.layers.len() } else { 0 };
        match k.key.as_str() {
            "escape" if self.busy() => self.cancel(cx),
            "escape" if matches!(self.step, Step::Look(_)) => self.back(cx),
            "escape" => cx.emit(Event::Close),
            "up" if layers > 0 => { self.layer = self.layer.saturating_sub(1); self.scroll.scroll_to_item(self.layer) }
            "down" if layers > 0 => { self.layer = (self.layer + 1).min(layers - 1); self.scroll.scroll_to_item(self.layer) }
            "tab" if self.typing() => self.field = if self.field == Field::File { Field::Folder } else { Field::File },
            // A typed file is added first, so that another can follow.
            "enter" if self.typing() && self.field == Field::File && !self.file.text.trim().is_empty() => {
                if let Err(e) = self.add_typed() { self.message = Some((true, e)) }
            }
            "enter" => self.go(cx),
            key if self.typing() => {
                match self.text().key(key, cmd, k.modifiers.shift, k.key_char.as_deref().filter(|_| !cmd)) {
                    Some(Clip::Copy(t)) => cx.write_to_clipboard(ClipboardItem::new_string(t)),
                    Some(Clip::Paste) => if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) { self.text().insert(&t) },
                    None => {}
                }
            }
            _ => {}
        }
    }

    fn button(&self, id: impl Into<gpui::ElementId>, glyph: Icon, label: &'static str, first: bool, able: bool) -> Stateful<Div> {
        let t = self.theme;
        let ink = if !able { t.faint() } else if first { t.on_accent() } else { t.text() };
        div().id(id).h(px(26.)).px_2().gap_1().flex().flex_none().items_center().whitespace_nowrap().border_1().text_color(ink)
            .border_color(if first && able { t.accent() } else { t.line() })
            .bg(if first && able { t.accent() } else { t.raise() })
            .when(able, |d| d.cursor_pointer().when(!first, |d| d.hover(move |s| s.bg(t.hover()))))
            .child(icon(glyph).size(px(13.)).text_color(ink))
            .child(label)
    }
    fn line(&self, label: &'static str, value: impl IntoElement) -> Div {
        div().flex().flex_none().items_center().gap_2().min_h(px(26.)).child(div().w(px(80.)).flex_none().text_color(self.theme.dim()).child(label)).child(value)
    }
    fn entry(&self, id: &'static str, field: Field, empty: &'static str, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let (text, on) = (if field == Field::File { &self.file } else { &self.folder }, self.field == field);
        div().flex_1().min_w_0().flex().gap_2()
            .child(div().id(id).flex_1().min_w_0().h(px(26.)).px_2().flex().items_center().bg(t.bg()).border_1().border_color(if on { t.accent() } else { t.line() }).cursor_text()
                .map(|d| if on { d.child(typed(text, &t)) } else if text.text.is_empty() { d.text_color(t.faint()).child(empty) } else { d.child(div().truncate().child(text.text.clone())) })
                .on_click(cx.listener(move |this, _, _, cx| { this.field = field; cx.notify() })))
            .child(self.button((id, 1usize), Icon::Folder, "Browse", false, !self.busy()).on_click(cx.listener(move |this, _, window, cx| if !this.busy() { this.browse(field, window, cx) })))
    }
    fn render_choice(&self, cx: &Context<Self>) -> Div {
        let t = self.theme;
        // The projects, then the files.
        let projects = self.projects.len();
        let row = |(i, f): (usize, &PathBuf)| {
            div().h(px(24.)).px_2().gap_2().flex().flex_none().items_center().when(i > 0, |d| d.border_t_1().border_color(t.line()))
                .child(div().flex_none().when(i < projects, |d| d.text_color(t.accent())).child(name(f)))
                .child(div().flex_1().min_w_0().truncate().text_color(t.faint()).child(f.parent().unwrap_or(Path::new("")).display().to_string()))
                .child(icon_button(("import-drop", i), Icon::Close, if i < projects { "Leave Out with Its Files" } else { "Leave Out" }, "", false, &t).on_click(cx.listener(move |this, _, _, cx| {
                    if this.busy() || this.projects.len() != projects || i >= projects + this.files.len() { return }
                    if i < projects { drop_project(&mut this.files, &mut this.projects, i) } else { drop_file(&mut this.files, &mut this.projects, i - projects) }
                    this.message = None;
                    cx.notify()
                })))
        };
        div().p_3().gap_2().flex().flex_col()
            .child(self.line("Files", self.entry("import-file", Field::File, "A board, a schematic or a project of another program", cx)))
            .when(!self.files.is_empty(), |d| d.child(self.line("", div().id("import-files").flex_1().min_w_0().max_h(px(150.)).overflow_y_scroll().border_1().border_color(t.line())
                .children(self.projects.iter().map(|p| &p.file).chain(&self.files).enumerate().map(row)))))
            .child(self.line("Folder", self.entry("import-folder", Field::Folder, "", cx)))
            .child(self.line("", div().min_w_0().truncate().text_color(t.dim()).child(self.place().map_or_else(|e| e, |p| format!("Written as {}", p.display())))))
            .child(self.line("", div().min_w_0().text_color(t.faint()).child(
                "Altium, Eagle, EasyEDA, PADS, Allegro, CADSTAR, DipTrace, Easy-PC, OrCAD, LTspice, P-CAD, Fabmaster, gEDA, Sprint Layout, Autotrax, TARGET 3001! and SolidWorks PCB")))
    }
    fn render_look(&self, look: &Look, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let chosen = look.layers.get(self.layer);
        let row = |id: (&'static str, usize), on: bool| div().id(id).h(px(22.)).px_2().gap_2().flex().flex_none().items_center().cursor_pointer().whitespace_nowrap()
            .when(on, |d| d.bg(t.active())).hover(move |s| s.bg(t.hover()));
        let head = |a: &'static str| div().h(px(22.)).px_2().flex().flex_none().items_center().bg(t.raise()).text_color(t.dim()).child(a);
        let from = look.layers.iter().enumerate().map(|(i, l)| {
            let (to, ink) = match (&l.to, &l.own) {
                (Some(to), _) => (to.as_str(), t.accent()),
                (_, Some(own)) => (own.as_str(), t.text()),
                _ => ("Left out", t.faint()),
            };
            row(("import-layer", i), i == self.layer).child(div().flex_1().min_w_0().truncate().child(l.name.clone())).child(div().w(px(90.)).flex_none().text_color(ink).child(to.to_owned()))
                .on_click(cx.listener(move |this, _, _, cx| { this.layer = i; cx.notify() }))
        });
        let own = chosen.map_or(String::new(), |l| l.own.as_ref().map_or("As proposed: left out".into(), |o| format!("As proposed: {o}")));
        let to = kicad_layers().into_iter().enumerate().map(|(i, l)| {
            let on = chosen.is_some_and(|c| c.to.as_ref().or(c.own.as_ref()) == Some(&l));
            row(("import-to", i), on).child(l.clone()).on_click(cx.listener(move |this, _, _, cx| if !this.busy() { this.send(Some(l.clone()), cx) }))
        });
        div().p_3().gap_2().flex().flex_col().flex_1().min_h_0()
            .children(look.found.iter().map(|f| div().flex().flex_none().gap_2().items_center()
                .child(icon(if f.board { Icon::Pcb } else { Icon::Schematic }).size(px(13.)).flex_none().text_color(t.accent()))
                .child(div().flex_none().max_w(px(240.)).truncate().child(name(&f.file)))
                .child(div().min_w_0().truncate().text_color(t.dim()).child(f.about.clone()))))
            .when(!look.layers.is_empty(), |d| d.child(div().flex_1().min_h_0().flex().gap_2()
                .child(div().flex_1().min_w_0().flex().flex_col().border_1().border_color(t.line())
                    .child(head("Layer").justify_between().child(div().w(px(90.)).child("KiCad layer")))
                    .child(div().id("import-layers").track_scroll(&self.scroll).flex_1().min_h_0().overflow_y_scroll().children(from)))
                .child(div().w(px(180.)).flex_none().flex().flex_col().border_1().border_color(t.line())
                    .child(head("Put it on"))
                    .child(row(("import-own", 0), false).text_color(t.dim()).child(own).on_click(cx.listener(|this, _, _, cx| if !this.busy() { this.send(None, cx) })))
                    .child(div().id("import-places").flex_1().min_h_0().overflow_y_scroll().children(to)))))
            .children(self.render_notes(&look.notes, px(110.)))
    }
    fn render_notes(&self, notes: &[String], most: gpui::Pixels) -> Option<Stateful<Div>> {
        let t = self.theme;
        (!notes.is_empty()).then(|| div().id("import-notes").flex_none().max_h(most).overflow_y_scroll().border_1().border_color(t.line())
            .children(notes.iter().enumerate().map(|(i, n)| div().px_2().py_1().when(i > 0, |d| d.border_t_1().border_color(t.line())).child(n.clone()))))
    }
}

impl gpui::EntityInputHandler for ImportProject {
    fn text_for_range(&mut self, range: std::ops::Range<usize>, adjusted: &mut Option<std::ops::Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        if !self.typing() {
            return None;
        }
        let (text, adj) = self.text().text_for_utf16_range(range);
        *adjusted = Some(adj);
        Some(text)
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<gpui::UTF16Selection> {
        self.typing().then(|| self.text().utf16_selection())
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        (self.typing() && self.ime_marked_utf16 > 0).then_some(0..self.ime_marked_utf16)
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.ime_marked_utf16) > 0 { cx.notify() }
    }
    fn replace_text_in_range(&mut self, range: Option<std::ops::Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_marked_utf16 = 0;
        if self.typing() { apply_ime_commit(self.text(), range, text); }
        cx.notify();
    }
    fn replace_and_mark_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, text: &str, _: Option<std::ops::Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.ime_marked_utf16 = if self.typing() { text.encode_utf16().count() } else { 0 };
        cx.notify();
    }
    fn bounds_for_range(&mut self, _: std::ops::Range<usize>, bounds: gpui::Bounds<gpui::Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<gpui::Bounds<gpui::Pixels>> {
        Some(crate::ui::caret::within(window, bounds))
    }
    fn character_index_for_point(&mut self, _: gpui::Point<gpui::Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for ImportProject {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = self.theme;
        let (body, next, able) = match &self.step {
            Step::Choose => (self.render_choice(cx), ("Continue", Icon::Check), !self.files.is_empty() || !self.file.text.is_empty()),
            Step::Look(look) => (self.render_look(look, cx), ("Import", Icon::Import), look.fits().is_ok()),
            Step::Done(project, said) => (div().p_3().gap_2().flex().flex_col().min_h_0()
                .child(div().flex().gap_2().items_center().child(icon(Icon::Check).flex_none().text_color(t.accent())).child(div().min_w_0().child(format!("Imported to {}", project.display()))))
                .children(self.render_notes(said, px(300.))), ("Open project", Icon::Project), true),
        };
        let (looking, done) = (matches!(&self.step, Step::Look(_)), matches!(&self.step, Step::Done(..)));
        let tall = matches!(&self.step, Step::Look(l) if !l.layers.is_empty());
        let message = self.message.clone().map(|(wrong, text)| {
            div().flex_none().px_3().py_1().flex().items_center().gap_2().border_t_1().border_color(t.line())
                .child(icon(if wrong { Icon::Warning } else { Icon::Info }).flex_none().text_color(if wrong { t.danger() } else { t.info() }))
                .child(div().min_w_0().child(text))
        });
        let foot = div().h(px(44.)).flex_none().px_2().gap_2().flex().items_center().border_t_1().border_color(t.line())
            .when((looking || done) && !self.busy(), |d| d.child(self.button("import-report", Icon::Save, "Save report", false, true).on_click(cx.listener(|this, _, _, cx| this.save_report(cx)))))
            .child(div().flex_1().text_color(t.dim()).child(match &self.stop {
                Some(stop) if stop.asked() => "Cancelling…",
                Some(_) if looking => "Importing…",
                Some(_) => "Reading the files…",
                None => "",
            }))
            .when(self.busy(), |d| d.child(self.button("import-stop", Icon::Close, "Cancel", false, true).on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))))
            .when(looking && !self.busy(), |d| d.child(self.button("import-back", Icon::ChevronLeft, "Back", false, true).on_click(cx.listener(|this, _, _, cx| this.back(cx)))))
            .child(self.button("import-go", next.1, next.0, true, able && !self.busy()).on_click(cx.listener(|this, _, _, cx| this.go(cx))));
        let (ime_focus, ime_entity) = (self.focus.clone(), cx.entity());
        let ime_hook = gpui::canvas(|_, _, _| {}, move |bounds, _, window, cx| {
            crate::ui::caret::begin(window, bounds);
            window.handle_input(&ime_focus, gpui::ElementInputHandler::new(bounds, ime_entity.clone()), cx);
        }).absolute().size_full();
        div().absolute().inset_0().p(px(24.)).flex().items_center().justify_center().occlude().bg(t.overlay_backdrop())
            .track_focus(&self.focus)
            .child(ime_hook)
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, cx| { this.focus.focus(window); cx.stop_propagation() }))
            .child(
                div().w(px(680.)).max_w_full().max_h_full().when(tall, |d| d.h(px(560.))).flex().flex_col().overflow_hidden().bg(t.panel()).border_1().border_color(t.rule())
                    .text_size(px(11.)).text_color(t.text())
                    .child(div().h(px(34.)).flex_none().pl_3().pr_1().gap_2().flex().items_center().border_b_1().border_color(t.line())
                        .child(icon(Icon::Import).text_color(t.accent()))
                        .child(div().flex_1().text_size(px(13.)).font_weight(FontWeight::BOLD).child(SharedString::from("Import Non-KiCad Project")))
                        .child(icon_button("import-close", Icon::Close, "Close", "Esc", false, &t).on_click(cx.listener(|_, _, _, cx| cx.emit(Event::Close)))))
                    .child(body)
                    .children(message)
                    .child(foot),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use serde_json::json;

    fn names(files: &[PathBuf]) -> Vec<String> {
        files.iter().map(|f| name(f)).collect()
    }

    #[test]
    fn a_file_brings_along_what_belongs_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let write = |n: &str, text: &str| {
            let p = n.split('/').fold(dir.path().to_path_buf(), |p, s| p.join(s));
            std::fs::write(&p, text).unwrap();
            p
        };
        let board = write("a.brd", "");
        assert_eq!(names(&with_companions(&board)), ["a.brd"]);
        let sheet = write("a.SCH", "");
        assert_eq!(names(&with_companions(&board)), ["a.brd", "a.SCH"]);
        assert_eq!(names(&with_companions(&sheet)), ["a.SCH", "a.brd"]);
        // An Altium project: the sheets inside others come with those, and what is gone is left out.
        write("B.PcbDoc", "");
        write("top.SchDoc", "|RECORD=33|TEXT=Power.schdoc");
        write("power.SchDoc", "");
        let project = write("p.PrjPcb", "[Document1]\r\nDocumentPath=power.SchDoc\r\n[Document2]\r\nDocumentPath=.\\top.SchDoc\r\nDocumentPath=gone.SchDoc\r\nDocumentPath=b.PCBDOC\r\nDocumentPath=notes.txt\r\n");
        assert_eq!(names(&with_companions(&project)), ["B.PcbDoc", "power.SchDoc", "top.SchDoc"]);
        let tops_of = |project: &Path| tops(&with_companions(project));
        assert_eq!(names(&tops_of(&project)), ["B.PcbDoc", "top.SchDoc"]);
        // Only a sheet symbol makes a sheet part of another, and only by its whole name.
        write("top.SchDoc", "|RECORD=4|TEXT=Power.SchDoc\r\n|RECORD=33|TEXT=.\\AuxPower.SchDoc;bus|UNIQUEID=X\0|RECORD=28|TEXT=see Power.SchDoc");
        write("AuxPower.SchDoc", "");
        write("Bus.SchDoc", "");
        let listed = ["top", "AuxPower", "power", "Bus"].map(|n| format!("DocumentPath={n}.SchDoc\r\n")).concat();
        assert_eq!(names(&tops_of(&write("q.PrjPcb", &listed))), ["power.SchDoc", "top.SchDoc"]);
        assert_eq!(sheets_in("\0|RECORD=33|Text=?|%UTF8%Text=Küche.SchDoc\0".as_bytes()), ["Küche.SchDoc"]);
        // Sheets of one name in several folders: the one that is meant from the folder of the sheet.
        for folder in ["Power", "Control"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
            write(&format!("{folder}/Shared.SchDoc"), "");
        }
        let project = write("r.PrjPcb", "DocumentPath=top.SchDoc\nDocumentPath=Power\\Shared.SchDoc\nDocumentPath=Control\\Shared.SchDoc\n");
        let tops = || tops_of(&project).iter().map(|p| p.strip_prefix(dir.path()).unwrap().to_string_lossy().replace('\\', "/")).collect::<Vec<_>>();
        write("top.SchDoc", "|RECORD=33|TEXT=Power\\shared");
        assert_eq!(tops(), ["Control/Shared.SchDoc", "top.SchDoc"]);
        write("top.SchDoc", "|RECORD=33|TEXT=Shared.SchDoc");
        assert_eq!(tops(), ["Control/Shared.SchDoc", "Power/Shared.SchDoc", "top.SchDoc"]);
        write("top.SchDoc", "");
        write("Power/Shared.SchDoc", "|RECORD=33|TEXT=..\\Control\\Shared.SchDoc");
        assert_eq!(tops(), ["Power/Shared.SchDoc", "top.SchDoc"]);
        // One that a sheet in another folder names too is handed over with it, as that one cannot find it.
        write("Power/Top.SchDoc", "|RECORD=33|TEXT=Shared");
        write("Power/Shared.SchDoc", "");
        write("Control/Other.SchDoc", "|RECORD=33|TEXT=shared.schdoc");
        std::fs::remove_file(dir.path().join("Control/Shared.SchDoc")).unwrap();
        let project = write("s.PrjPcb", "DocumentPath=Power\\Top.SchDoc\nDocumentPath=Power\\Shared.SchDoc\nDocumentPath=Control\\Other.SchDoc\n");
        let (tops, listed) = (tops_of(&project), vec![altium_listed(&project)]);
        assert_eq!(names(&tops), ["Other.SchDoc", "Top.SchDoc"]);
        let all = with_elsewhere(&tops, &listed).unwrap();
        assert_eq!(names(&all), ["Other.SchDoc", "Shared.SchDoc", "Top.SchDoc"]);
        assert_eq!(with_elsewhere(&tops[1..], &listed).unwrap(), tops[1..]);
        assert_eq!(with_elsewhere(&listed[0], &listed).unwrap(), all);
        assert_eq!(with_companions(&project), all);
        let missing = |file: &str| format!("The file {file} of sheet X was not found; the sheet is empty.");
        assert!(comes_along(&missing("shared"), &all) && comes_along(&missing("sub\\Shared.SchDoc"), &all));
        assert!(!comes_along(&missing("other2"), &all) && !comes_along("Font shared was not found", &all));
        // Another project with a sheet of that name: each sheet has its own project's, or it is refused.
        std::fs::create_dir_all(dir.path().join("Two/sub")).unwrap();
        write("Two/Main.SchDoc", "|RECORD=33|TEXT=Shared");
        let theirs = write("Two/Shared.SchDoc", "");
        write("Two/sub/Extra.SchDoc", "|RECORD=33|TEXT=Shared");
        let two = write("Two/u.PrjPcb", "DocumentPath=Main.SchDoc\nDocumentPath=Shared.SchDoc\nDocumentPath=sub\\Extra.SchDoc\n");
        let (mut files, mut lists) = ([tops.clone(), tops_of(&two)].concat(), [&project, &two].map(|p| Project { file: p.clone(), listed: altium_listed(p) }).to_vec());
        let no = with_elsewhere(&files, &lists.iter().map(|p| p.listed.clone()).collect::<Vec<_>>()).unwrap_err();
        assert!(no.contains(&*theirs.to_string_lossy()) && no.contains(&*listed[0][1].to_string_lossy()), "{no}");
        // Two projects share a sheet and each has another file for the one in it.
        for (at, text) in [("Common/Mid", "|RECORD=33|TEXT=Leaf"), ("Pa/T", "|RECORD=33|TEXT=..\\Common\\Mid"), ("Pb/T", "|RECORD=33|TEXT=..\\Common\\Mid"), ("Pa/Leaf", ""), ("Pb/Leaf", "")] {
            std::fs::create_dir_all(dir.path().join(at).parent().unwrap()).unwrap();
            write(&format!("{at}.SchDoc"), text);
        }
        let [a, b] = ["Pa", "Pb"].map(|p| write(&format!("{p}/p.PrjPcb"), "DocumentPath=T.SchDoc\nDocumentPath=Leaf.SchDoc\nDocumentPath=..\\Common\\Mid.SchDoc\n"));
        for [one, other] in [[&a, &b], [&b, &a]] {
            let files = [tops_of(one), tops_of(other)].concat();
            let no = with_elsewhere(&files, &[altium_listed(one), altium_listed(other)]).unwrap_err();
            assert!(["Pa", "Pb"].iter().all(|p| no.contains(&*dir.path().join(p).to_string_lossy())), "{no}");
            assert!(with_elsewhere(&tops_of(one), &[altium_listed(one)]).is_ok());
        }
        // One that only one of them has is not the other's.
        let less = write("Pb/less.PrjPcb", "DocumentPath=T.SchDoc\nDocumentPath=..\\Common\\Mid.SchDoc\n");
        assert!(with_elsewhere(&tops_of(&less), &[altium_listed(&less)]).is_ok());
        for [one, other] in [[&a, &less], [&less, &a]] {
            let both = [tops_of(one), tops_of(other)].concat();
            assert!(with_elsewhere(&both, &[altium_listed(one), altium_listed(other)]).unwrap_err().contains("which is not there"));
        }
        // The same file written in two ways is one.
        let c = write("Pb/c.PrjPcb", "DocumentPath=T.SchDoc\nDocumentPath=..\\Pa\\Leaf.SchDoc\nDocumentPath=..\\Common\\Mid.SchDoc\n");
        let shared = [tops_of(&a), tops_of(&c)].concat();
        assert!(with_elsewhere(&shared, &[altium_listed(&a), altium_listed(&c)]).is_ok());
        // A sheet of neither project does not get what one of them needs.
        std::fs::create_dir(dir.path().join("Loose")).unwrap();
        let loose = [tops.clone(), vec![write("Loose/L.SchDoc", "|RECORD=33|TEXT=Shared")]].concat();
        assert!(with_elsewhere(&loose, &listed).unwrap_err().contains("which is not there"));
        assert_eq!(with_elsewhere(&loose[2..], &[]).unwrap(), loose[2..]);
        // Nor what one of them has as a top, but it does get another file that is of no project.
        let top = [vec![theirs.clone()], loose[2..].to_vec()].concat();
        assert!(with_elsewhere(&top, &[vec![theirs.clone()]]).unwrap_err().contains("which is not there"));
        assert_eq!(with_elsewhere(&top, &[]).unwrap(), top);
        // The import is told of one project: two are refused by name until the sheets of one are gone.
        let no = altium_project(&files, &lists).unwrap_err();
        assert!([&project, &two].iter().all(|p| no.contains(&*p.to_string_lossy())), "{no}");
        // Projects can share a sheet, which then stays for the other.
        let both = [&a, &b].map(|p| Project { file: p.clone(), listed: altium_listed(p) }).to_vec();
        for i in [0, 1] {
            let (mut all, mut left) = ([altium_documents(&a), altium_documents(&b)].concat(), both.clone());
            assert!(altium_project(&all, &left).is_err());
            drop_project(&mut all, &mut left, i);
            assert_eq!(altium_project(&all, &left), Ok(Some(both[1 - i].file.as_path())));
            assert!(all.iter().all(|f| both[1 - i].listed.contains(f)) && names(&all).contains(&"Mid.SchDoc".into()));
        }
        drop_file(&mut files, &mut lists, 0);
        assert_eq!((files.len(), lists.len()), (3, 2));
        assert!(altium_project(&files, &lists).is_err());
        drop_file(&mut files, &mut lists, 0);
        assert_eq!(altium_project(&files, &lists), Ok(Some(two.as_path())));
        assert_eq!(altium_project(&[board.clone()], &lists), Ok(None));
        assert_eq!((names(&files), lists.len()), (vec!["Main.SchDoc".into(), "Extra.SchDoc".into()], 1));
        assert_eq!(names(&with_elsewhere(&files, &[lists[0].listed.clone()]).unwrap()), ["Main.SchDoc", "Shared.SchDoc", "Extra.SchDoc"]);
        // Of sheets that contain each other the first stays, also beside another top.
        write("x.SchDoc", "|RECORD=33|TEXT=y");
        write("y.SchDoc", "|RECORD=33|TEXT=x");
        let project = write("t.PrjPcb", "DocumentPath=Bus.SchDoc\nDocumentPath=x.SchDoc\nDocumentPath=y.SchDoc\n");
        assert_eq!(names(&tops_of(&project)), ["Bus.SchDoc", "x.SchDoc"]);
        assert_eq!(names(&with_companions(&write("b.PrjPcb", "[Design]\r\n"))), ["B.PcbDoc"]);
        assert_eq!(names(&with_companions(&write("none.PrjPcb", ""))), ["none.PrjPcb"]);
    }

    #[test]
    fn a_name_that_two_sheets_have_means_the_one_that_kicad_takes() {
        let dir = tempfile::tempdir().unwrap();
        let sheets: Vec<PathBuf> = ["a/Top", "b/p0", "c/Shared", "d/p1", "d/p2", "d/p3", "d/p4", "d/p5", "d/p6", "d/p7", "e/Shared"].iter().map(|n| dir.path().join(format!("{n}.SchDoc"))).collect();
        for sheet in &sheets {
            std::fs::create_dir_all(sheet.parent().unwrap()).unwrap();
            std::fs::write(sheet, if sheet.ends_with("Top.SchDoc") { "|RECORD=33|TEXT=Shared" } else { "" }).unwrap();
        }
        // sch10 comes before sch2, though the files are handed over by their paths.
        assert_eq!(searched(&sheets)[2], &sheets[10]);
        let mut listed = sheets.clone();
        listed.reverse();
        assert_eq!(with_elsewhere(&sheets, &[listed.clone()]).unwrap(), sheets);
        // Without that many the other would come first, and is not taken in silence.
        let fewer = [&sheets[..1], &sheets[2..3]].concat();
        assert!(with_elsewhere(&fewer, &[listed]).unwrap_err().contains(&*sheets[10].to_string_lossy()));
    }

    #[test]
    fn a_report_tells_what_is_there_and_where_the_layers_go() {
        let mut look = Look::default();
        look.add(Path::new("/a/a.brd"), true, &json!({"source_format": "Eagle", "statistics": {"footprints": 1, "tracks": 2, "vias": 0, "zones": 3}, "errors": [], "warnings": ["Odd"],
            "layer_mapping": {"200bmp": {"kicad_layer": "UNDEFINED"}, "Top": {"kicad_layer": "F.Cu"}, "tDocu": {"kicad_layer": "F.Fab"}}}));
        look.add(Path::new("/a/a.sch"), false, &json!({"source_format": "EAGLE", "statistics": {"sheets": 2, "symbols": 24, "renamed_board_nets": 0}}));
        assert_eq!(look.found.iter().map(|f| f.about.as_str()).collect::<Vec<_>>(), ["Eagle board: 1 footprint, 2 tracks, 0 vias, 3 zones", "EAGLE schematic: 2 sheets, 24 symbols"]);
        assert_eq!(look.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Top", "tDocu", "200bmp"]);
        assert_eq!((look.notes.clone(), look.map()), (vec!["Odd".to_owned()], None));
        look.layers[1].to = Some("User.1".into());
        assert_eq!(look.map(), Some(json!({"tDocu": "User.1"})));
        assert!(look.fits().is_ok());
        look.add(Path::new("/a/b.sch"), false, &json!({}));
        assert!(look.fits().unwrap_err().contains("one of these schematics"));
        // Altium's can be several, beside one board of Altium's.
        let altium = |files: &[&str]| {
            let mut look = Look::default();
            files.iter().for_each(|f| look.add(Path::new(f), f.ends_with("PcbDoc"), &json!({})));
            look.fits()
        };
        assert!(altium(&["a.SchDoc", "b.PcbDoc", "c.SCHDOC"]).is_ok());
        assert!(altium(&["a.PcbDoc", "b.PcbDoc", "c.SchDoc"]).unwrap_err().contains("one board"));
        assert!(altium(&["a.SchDoc", "b.sch"]).is_err() && altium(&["a.SchDoc", "b.SchDoc", "c.brd"]).is_err());
    }

    #[test]
    fn what_the_importer_says_is_told_in_plain_words() {
        let said = "Importing 'a' using Eagle format...\nFont 'X' not found; substituting 'Y'.\nFont 'X' not found; substituting 'Y'.\n\nSetting schematic symbol 'R1' library\nCreated project 'x'\n";
        assert_eq!(remarks(said), ["Font 'X' not found; substituting 'Y'."]);
        assert_eq!(why("error: import: unsupported command or options\n", "a.brd"), "a.brd has something in it that cannot be imported here yet");
        assert_eq!(why("No PCB importer recognizes the file format of 'a.txt'\nNo schematic importer recognizes the file format of 'a.txt'\n", "a.txt"), "a.txt is of no program that can be imported");
        assert_eq!(refused(said), None);
        let no = "Layer map entry 'Dimension' -> 'F.SilkS' is not a permitted target for this layer; using automatic mapping instead\n";
        assert_eq!(refused(no).unwrap(), "Not possible in this format: 'Dimension' to 'F.SilkS'. Choose another layer, or as proposed");
        assert_eq!(why("error: Input file is odd\n", "a.txt"), "Input file is odd");
    }

    #[test]
    fn a_late_cancel_does_not_hide_a_project_that_is_there() {
        let done = || Ok(Step::Done("/a/a.kicad_pro".into(), vec![]));
        assert!(matches!(in_time(true, done()), Ok(Step::Done(..))) && matches!(in_time(false, done()), Ok(Step::Done(..))));
        assert!(matches!(in_time(true, Ok(Step::Look(Look::default()))), Err(e) if e == crate::nng::progress::STOPPED));
        assert!(matches!(in_time(true, Err("killed".into())), Err(e) if e == crate::nng::progress::STOPPED));
        assert!(matches!(in_time(false, Err("odd".into())), Err(e) if e == "odd"));
    }

    #[test]
    fn a_typed_path_never_begins_at_a_project_that_is_not_there() {
        assert!(place("${KIPRJMOD}/imports", None).is_err() && place("${KIPRJMOD}/imports", Some(Path::new("/b"))).is_err());
        let odd = std::env::temp_dir().join("${KIPRJMOD}");
        assert_eq!(place(&odd.to_string_lossy(), Some(&odd)), Ok(odd));
    }

    #[test]
    fn folders_made_for_nothing_go_again() {
        let dir = tempfile::tempdir().unwrap();
        let (deep, old) = (dir.path().join("a/b"), dir.path().join("old"));
        std::fs::create_dir(&old).unwrap();
        assert!(within::<()>(&deep, || { assert!(deep.is_dir()); Err("no".into()) }).is_err());
        assert!(!dir.path().join("a").exists());
        assert!(within::<()>(&old, || Err("no".into())).is_err() && old.is_dir());
        // Named by way of a folder that is not there yet.
        assert!(within::<()>(&dir.path().join("new/../old"), || Err("no".into())).is_err());
        assert!(old.is_dir() && !dir.path().join("new").exists());
        std::fs::write(dir.path().join("file"), "").unwrap();
        assert!(within(&dir.path().join("n/../file/x"), || Ok(())).unwrap_err().contains("Cannot make") && !dir.path().join("n").exists());
        // What somebody else has put there stays.
        assert!(within::<()>(&deep, || { std::fs::write(deep.join("f"), "").unwrap(); Err("no".into()) }).is_err() && deep.join("f").is_file());
        assert!(within(&dir.path().join("c"), || Ok(())).is_ok() && dir.path().join("c").is_dir());
    }

    #[test]
    fn a_project_never_goes_over_anything() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("p");
        assert!(free(&to).is_ok());
        std::fs::create_dir(&to).unwrap();
        assert!(free(&to).is_ok());
        std::fs::write(to.join("a"), "").unwrap();
        assert!(free(&to).is_err() && free(&to.join("a")).is_err());
    }
}

#[cfg(test)]
#[path = "import_project_window.rs"]
mod window_tests;
