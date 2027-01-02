//! The project's local history: every save and, a while after a change, every unsaved state is a version of it, as
//! in KiCad and in the same repository. Compare with History shows what has changed since one of them.
#[path = "local_history/repo.rs"]
pub(super) mod repo;

use super::compare_file::{CompareKind, build_compare_pages, diff_sexpr_documents};
use super::*;
use crate::editors::sexpr;
use crate::engine::{Mark, Stamp};
use repo::{History, Made, Project, Settings};
use std::sync::{LazyLock, Mutex};

const TICK: Duration = Duration::from_secs(1);
/// How long the person has to pause before an autosave takes the document's text.
const PAUSE: Duration = Duration::from_secs(2);

/// What unsaved changes of a file are at. Panes share their documents, so they share this too.
#[derive(Default)]
struct Waiting {
    /// Since when it has any, and since when they are these.
    since: Option<Instant>,
    mark: Option<(Mark, Instant)>,
    kept: Option<Mark>,
    /// The file as it was when the changes began, or was last put in the history.
    disk: Option<Stamp>,
}
static WAITING: LazyLock<Mutex<HashMap<PathBuf, Waiting>>> = LazyLock::new(Default::default);
/// One of us at a time, so that only other programs find the repository in use.
static TURN: Mutex<()> = Mutex::new(());
/// Why a save is not in the history, until somebody is told.
static FAILED: Mutex<Option<String>> = Mutex::new(None);

#[derive(Debug, PartialEq)]
enum Next {
    Wait,
    Keep,
    /// It was saved in a way that did not tell.
    Saved,
    /// All of it was taken back, so what was kept of it is nothing to go back to.
    Undone,
}
impl Waiting {
    fn next(&mut self, now: Instant, after: Duration, dirty: bool, mark: Mark, disk: Option<Stamp>, busy: bool) -> Next {
        if !dirty {
            let had = self.since.take().is_some();
            let (changed, kept) = (had && self.disk != disk, self.kept.take().is_some());
            self.mark = None;
            self.disk = disk;
            return if changed { Next::Saved } else if kept { Next::Undone } else { Next::Wait };
        }
        let since = *self.since.get_or_insert(now);
        let of = self.mark.get_or_insert((mark, now));
        if of.0 != mark {
            *of = (mark, now);
        }
        let still = now.duration_since(of.1) >= PAUSE.min(after);
        if after.is_zero() || busy || !still || self.kept == Some(mark) || now.duration_since(since) < after {
            return Next::Wait;
        }
        (self.kept, self.since) = (Some(mark), Some(now));
        Next::Keep
    }
}

/// The kind of a document as the history's tags have it, and the title of its saves.
fn kind_of(file: &Path) -> Option<(&'static str, &'static str)> {
    match file.extension()?.to_str()? {
        "kicad_pcb" => Some(("pcb", "PCB Save")),
        "kicad_sch" => Some(("sch", "SCH Save")),
        _ => None,
    }
}
pub(super) fn settings() -> Settings {
    Settings::read(crate::engine::kicad_settings().as_deref())
}
pub(super) fn history_of(file: &Path, settings: &Settings) -> Option<(History, Project)> {
    let project = Project::of(file)?;
    let folder = project.history(settings, crate::engine::kicad_settings().as_deref());
    Some((History::new(folder, project.clone()), project))
}
/// The settings, rules and tables that a document is read with, which belong to its version.
pub(super) fn along(project: &Project) -> Vec<PathBuf> {
    let dir = project.dir();
    let all = [project.file.clone(), project.file.with_extension("kicad_dru"), dir.join("fp-lib-table"), dir.join("sym-lib-table")];
    all.into_iter().filter(|f| f.is_file()).collect()
}
/// Says it in the next pane that has nothing else to say.
pub(super) fn tell(why: String) {
    let mut all = FAILED.lock().unwrap_or_else(|e| e.into_inner());
    *all = Some(all.take().map_or(why.clone(), |w| if w.contains(&why) { w } else { format!("{w}\n{why}") }));
}
/// Adds a version, also when another editor happens to write its own at this moment.
pub(super) fn record(history: &History, files: &[(String, Vec<u8>)], title: &str, saved: Option<&str>) -> Result<Made, String> {
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    record_in_turn(history, files, title, saved)
}
fn record_in_turn(history: &History, files: &[(String, Vec<u8>)], title: &str, saved: Option<&str>) -> Result<Made, String> {
    let mut tries = 0;
    loop {
        match history.record(files, title, saved) {
            Err(e) if tries < 10 && e.contains("in use by") => tries += 1,
            done => return done,
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
/// Puts files that were just saved in the history. Without a project there is none.
pub(super) fn keep_saved(files: &[PathBuf], settings: &Settings) -> Result<(), String> {
    if !settings.on {
        return Ok(());
    }
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    // A version for each project and kind of document.
    let mut groups: Vec<(&str, &str, Project, Vec<&PathBuf>)> = vec![];
    for file in files {
        let Some(((kind, title), project)) = kind_of(file).zip(Project::of(file)) else { continue };
        match groups.iter_mut().find(|g| g.0 == kind && g.2 == project) {
            Some(group) => group.3.push(file),
            None => groups.push((kind, title, project, vec![file])),
        }
    }
    let folder = crate::engine::kicad_settings();
    for (kind, title, project, files) in groups {
        if settings.archives {
            // Then only the recovery files are looked after here: KiCad makes the archives.
            for kept in files.iter().filter_map(|f| project.autosave(f, settings, folder.as_deref())) {
                let _ = std::fs::remove_file(kept);
            }
            continue;
        }
        let mut texts = vec![];
        for f in files.into_iter().chain(&along(&project)) {
            let Some(name) = project.name(f) else { continue };
            texts.push((name, std::fs::read(f).map_err(|e| format!("{}: {e}", f.display()))?));
        }
        let history = History::new(project.history(settings, folder.as_deref()), project);
        record_in_turn(&history, &texts, title, Some(kind))?;
        history.trim(settings.limit)?;
    }
    Ok(())
}
/// Keeps the text of a document that has unsaved changes.
pub(super) fn keep_unsaved(file: &Path, text: String, settings: &Settings) -> Result<(), String> {
    let Some((history, project)) = history_of(file, settings).filter(|_| settings.on) else { return Ok(()) };
    let _turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
    if settings.archives {
        let Some(to) = project.autosave(file, settings, crate::engine::kicad_settings().as_deref()) else { return Ok(()) };
        if let Some(dir) = to.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        return crate::engine::persist(&to, text.as_bytes()).map_err(|e| format!("{}: {e}", to.display()));
    }
    let Some(name) = project.name(file) else { return Ok(()) };
    if history.record(&[(name, text.into_bytes())], "Autosave", None)? == Made::Snapshot {
        history.trim(settings.limit)?;
    }
    Ok(())
}

/// "3 min ago".
pub(super) fn ago(at: i64, now: i64) -> String {
    match (now - at).max(0) {
        0..60 => "just now".into(),
        s @ 60..3600 => format!("{} min ago", s / 60),
        s @ 3600..86_400 => format!("{} h ago", s / 3600),
        s @ 86_400..172_800 => format!("{} day ago", s / 86_400),
        s => format!("{} days ago", s / 86_400),
    }
}
pub(super) fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// A version to compare with, by the name it is offered under.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Version {
    pub label: String,
    id: git2::Oid,
}

/// A document's file and its text as it is now.
type Now = (PathBuf, String);
/// How the documents differ from their files in a version: a page for the first of them, and for each other one that differs.
fn pages(kind: CompareKind, history: &History, project: &Project, version: &Version, all: &[Now]) -> Result<(bool, Vec<crate::engine::resolution::Page>), String> {
    let mut out = vec![];
    let mut differs = false;
    for (i, (file, text)) in all.iter().enumerate() {
        let shown = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let then = project.name(file).map(|name| history.file(version.id, &name)).transpose()?.flatten();
        let live = sexpr::parse(text).map_err(|e| format!("Cannot parse {shown}: {e:?}"))?;
        let empty = format!("({})", kind.root_key());
        let old = then.as_ref().map_or(empty.into(), |t| String::from_utf8_lossy(t));
        let old = sexpr::parse(&old).map_err(|e| format!("Could not compare against the selected snapshot: {e:?}"))?;
        let diff = diff_sexpr_documents(kind, &live, &old);
        differs |= !diff.is_empty();
        if i > 0 && diff.is_empty() {
            continue;
        }
        for mut page in build_compare_pages(kind, file, Path::new(&version.label), &diff) {
            page.title = shown.clone();
            out.push(page);
        }
    }
    Ok((differs, out))
}

impl KicadBloodPane {
    /// Looks for unsaved changes to keep, for as long as the pane is there.
    pub(super) fn watch_unsaved(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                if this.update(cx, |this, cx| this.keep_changes(Instant::now(), cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
    }
    pub(super) fn keep_changes(&mut self, now: Instant, cx: &mut Context<Self>) {
        self.follow_rescue(cx);
        if self.message.is_none() && let Some(why) = FAILED.lock().unwrap_or_else(|e| e.into_inner()).take() {
            self.message = Some(why);
            cx.notify();
        }
        let mut read = None;
        let mut jobs = vec![];
        {
            let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
            for sheet in self.sheets.values_mut().chain(self.parked_schematics.values_mut()) {
                let file = sheet.doc.path().to_owned();
                if kind_of(&file).is_none() || sheet.doc.superseded() {
                    continue;
                }
                let of = waiting.entry(file.clone()).or_default();
                let dirty = sheet.doc.dirty();
                let settings = read.get_or_insert_with(settings);
                let next = of.next(now, settings.after, dirty, sheet.doc.mark(), Stamp::of(&file), sheet.tools.busy());
                if next != Next::Wait {
                    jobs.push((file, next));
                }
            }
        }
        let Some(settings) = read.filter(|s| s.on) else { return };
        for (file, next) in jobs {
            let settings = settings.clone();
            let work = cx.background_executor().spawn(async move {
                match next {
                    Next::Saved => {
                        let files = [file];
                        keep_saved(&files, &settings).map(|()| super::rescue_autosave::saved(&files))
                    }
                    Next::Undone => {
                        super::rescue_autosave::given_up(&[file], &settings);
                        Ok(())
                    }
                    _ => keep_unsaved(&file, crate::engine::text_of(&file)?, &settings),
                }
            });
            cx.spawn(async move |this, cx| {
                let done = work.await;
                let _ = this.update(cx, |this, cx| {
                    let say = match done {
                        Ok(()) => None,
                        // The next one will do.
                        Err(e) if e.contains("in use") => None,
                        Err(e) => Some(e),
                    };
                    if this.message.is_none() && say.is_some() {
                        this.message = say;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }
    /// Puts what was just saved in the history, off this thread unless `wait`.
    pub(super) fn keep_saves(&mut self, files: Vec<PathBuf>, wait: bool) {
        if files.is_empty() {
            return;
        }
        {
            // They are told of, so they are not to be found once more.
            let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
            for file in &files {
                let of = waiting.entry(file.clone()).or_default();
                (of.since, of.disk) = (None, Stamp::of(file));
            }
        }
        let work = move || {
            let settings = settings();
            match keep_saved(&files, &settings) {
                Ok(()) => super::rescue_autosave::saved(&files),
                Err(e) => tell(format!("Saved, but not kept in the local history: {e}")),
            }
        };
        if wait {
            work();
        } else {
            std::thread::spawn(work);
        }
    }

    pub(super) fn compare_with_history(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let (kind, what) = match self.mode() {
            EditorMode::Pcb => (CompareKind::Board, "board"),
            EditorMode::Schematic => (CompareKind::Schematic, "schematic"),
            _ => return Err("Compare with History is for a board or a schematic".into()),
        };
        if self.sheet()?.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let file = self.sheet()?.doc.path().to_owned();
        let settings = settings();
        let (history, project) = history_of(&file, &settings).filter(|_| file.is_file()).ok_or_else(|| format!("Save the {what} in a project before comparing against local history."))?;
        let files = self.compared(&file);
        self.message = Some("Reading the local history…".into());
        let work = cx.background_executor().spawn(async move {
            let all = history.snapshots()?;
            if all.is_empty() {
                return Err("No local history snapshots for this project.".into());
            }
            let name = project.name(&files[0]).unwrap_or_default();
            let versions = history.versions(&format!(".{}", kind.extension()), &name)?;
            let now = now();
            let versions: Vec<Version> = versions.into_iter().map(|s| Version { label: format!("{}, {} ({})", s.title, ago(s.at, now), &s.id.to_string()[..8]), id: s.id }).collect();
            if versions.is_empty() {
                return Err(format!("No local history snapshots change this {what}."));
            }
            let texts = files.iter().map(|f| Ok((f.clone(), crate::engine::text_of(f)?))).collect::<Result<Vec<Now>, String>>()?;
            // The first one that is not as it is now, for there is something to see in that one.
            let mut first = 0;
            for (i, v) in versions.iter().enumerate() {
                if pages(kind, &history, &project, v, &texts).is_ok_and(|p| p.0) {
                    first = i;
                    break;
                }
            }
            Ok((versions, first))
        });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                this.message = None;
                match found {
                    _ if !this.sheet().is_ok_and(|s| s.doc.path() == file) => {}
                    Ok((versions, first)) => {
                        let label = versions[first].label.clone();
                        this.ask(Ask::Version { of: file, versions }, label);
                    }
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    /// The one in view first, then the other sheets of its schematic.
    fn compared(&mut self, file: &Path) -> Vec<PathBuf> {
        let mut files = vec![file.to_owned()];
        if self.mode() == EditorMode::Schematic {
            let _ = self.reread_tree();
            for sheet in self.hierarchy.tree.iter().flat_map(|t| t.nodes.iter().map(|n| &n.file).chain([&t.root_file])) {
                if !files.contains(sheet) {
                    files.push(sheet.clone());
                }
            }
        }
        files
    }
    pub(super) fn version_answer(&mut self, of: PathBuf, versions: Vec<Version>, value: String, cx: &mut Context<Self>) {
        let Some(version) = versions.iter().find(|v| v.label == value).cloned() else {
            self.message = Some(format!("There is no version {value}"));
            return self.ask(Ask::Version { of, versions }, value);
        };
        if !self.sheet().is_ok_and(|s| s.doc.path() == of) {
            self.message = Some(format!("{} is no longer shown", of.display()));
            return;
        }
        let (kind, title) = match self.mode() {
            EditorMode::Pcb => (CompareKind::Board, "Compare Board with History"),
            _ => (CompareKind::Schematic, "Compare Schematic with History"),
        };
        let files = self.compared(&of);
        let work = cx.background_executor().spawn(async move {
            let (history, project) = history_of(&of, &settings()).ok_or("The project is gone")?;
            let texts = files.into_iter().map(|f| crate::engine::text_of(&f).map(|t| (f, t))).collect::<Result<Vec<Now>, String>>()?;
            pages(kind, &history, &project, &version, &texts)
        });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok((_, pages)) => this.resolution = Some(resolution::Report::static_report(title, pages)),
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn project(board: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.kicad_pro"), "{}").unwrap();
        let pcb = dir.path().join("a.kicad_pcb");
        std::fs::write(&pcb, board).unwrap();
        (dir, pcb)
    }
    #[test]
    fn unsaved_changes_are_kept_after_a_pause_and_once() {
        let (mut w, start) = (Waiting::default(), Instant::now());
        let after = Duration::from_secs(5);
        let at = |s: u64| start + Duration::from_secs(s);
        let mark = |r: u64| (r, 0, None);
        let mut next = |s, dirty, r, busy| w.next(at(s), after, dirty, mark(r), None, busy);
        assert_eq!(next(0, false, 1, false), Next::Wait);
        assert_eq!(next(1, true, 2, false), Next::Wait);
        // Five seconds later, but the person is still at it.
        assert_eq!(next(6, true, 3, false), Next::Wait);
        assert_eq!(next(8, true, 3, true), Next::Wait, "a tool is in use");
        assert_eq!(next(9, true, 3, false), Next::Keep);
        assert_eq!(next(20, true, 3, false), Next::Wait, "these are kept");
        assert_eq!(next(21, true, 4, false), Next::Wait);
        assert_eq!(next(23, true, 4, false), Next::Keep);
        let mut never = Waiting::default();
        never.next(at(0), Duration::ZERO, true, mark(1), None, false);
        assert_eq!(never.next(at(900), Duration::ZERO, true, mark(1), None, false), Next::Wait);
    }
    #[test]
    fn a_save_that_did_not_tell_is_found_and_an_undo_is_not() {
        let (_dir, pcb) = project("1");
        let mut w = Waiting::default();
        let after = Duration::from_secs(5);
        let mut next = |dirty| w.next(Instant::now(), after, dirty, (1, 0, None), Stamp::of(&pcb), false);
        next(false);
        next(true);
        assert_eq!(next(false), Next::Wait, "taken back");
        next(true);
        std::fs::write(&pcb, "two").unwrap();
        assert_eq!(next(false), Next::Saved);
        assert_eq!(next(false), Next::Wait);
    }
    #[test]
    fn a_board_is_compared_with_its_versions() {
        let part = |v: &str| format!(r#"(kicad_pcb (version 20260826) (footprint "R:R" (uuid "00000000-0000-0000-0000-000000000001") (property "Reference" "R1") (property "Value" "{v}")))"#);
        let (_dir, pcb) = project(&part("10k"));
        let settings = Settings::default();
        keep_saved(&[pcb.clone()], &settings).unwrap();
        keep_unsaved(&pcb, part("22k"), &settings).unwrap();
        let (history, project) = history_of(&pcb, &settings).unwrap();
        let all = history.versions(".kicad_pcb", "a.kicad_pcb").unwrap();
        assert_eq!(all.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(), ["Autosave", "PCB Save"]);
        assert!(history.file(all[1].id, "a.kicad_pro").unwrap().is_some(), "with the project's settings");
        let live = [(pcb.clone(), part("22k"))];
        let of = |i: usize| pages(CompareKind::Board, &history, &project, &Version { label: "v".into(), id: all[i].id }, &live).unwrap();
        assert!(!of(0).0);
        let (differs, shown) = of(1);
        assert!(differs);
        let text: String = shown[0].parts[0].lines.iter().map(|l| l.1.as_str()).collect::<Vec<_>>().join("\n");
        assert!(text.contains("Modified (1)") && text.contains("R1 (22k)"), "{text}");
        assert_eq!(shown[0].title, "a.kicad_pcb");
    }
    /// KICAD_HISTORIES: a folder of copied projects, each with the `.history` KiCad made of it.
    #[test]
    #[ignore = "requires KICAD_HISTORIES, git and the Blood runtime"]
    fn histories_that_kicad_wrote_are_read_and_compared() {
        let git = |at: &Path, args: &[&str]| std::process::Command::new("git").arg("-C").arg(at).args(args).output().unwrap().stdout;
        let (mut projects, mut versions, mut compared) = (0, 0, 0);
        for folder in std::fs::read_dir(std::env::var_os("KICAD_HISTORIES").unwrap()).unwrap() {
            let folder = folder.unwrap().path();
            let mut seen = false;
            for file in std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().path()) {
                if kind_of(&file).is_none() { continue }
                let ending = format!(".{}", file.extension().unwrap().to_str().unwrap());
                let Some(project) = Project::of(&file) else { continue };
                let history = History::new(folder.join(".history"), project.clone());
                let all = history.snapshots().unwrap_or_else(|e| panic!("{}: {e}", folder.display()));
                let listed = String::from_utf8(git(&folder.join(".history"), &["log", "--first-parent", "--format=%H"])).unwrap();
                assert_eq!(all.iter().map(|s| s.id.to_string()).collect::<Vec<_>>(), listed.lines().collect::<Vec<_>>(), "{}", folder.display());
                seen = true;
                let Some(name) = project.name(&file) else { continue };
                let own = history.versions(&ending, &name).unwrap();
                for v in &own {
                    let bytes = history.file(v.id, &name).unwrap().unwrap();
                    assert!(bytes == git(&folder.join(".history"), &["show", &format!("{}:{name}", v.id)]), "{} {name}", folder.display());
                    versions += 1;
                }
                // The newest and the oldest against the file as it is.
                let kind = if ending == ".kicad_pcb" { CompareKind::Board } else { CompareKind::Schematic };
                let now = vec![(file.clone(), crate::engine::text_of(&file).unwrap())];
                for v in own.first().into_iter().chain(own.last()) {
                    let version = Version { id: v.id, label: v.title.clone() };
                    let (_, shown) = pages(kind, &history, &project, &version, &now).unwrap_or_else(|e| panic!("{} {name} {}: {e}", folder.display(), v.id));
                    assert!(!shown.is_empty());
                    compared += 1;
                }
            }
            projects += usize::from(seen);
        }
        println!("{projects} projects, {versions} versions read, {compared} compared");
        assert!(projects > 0 && versions > 0 && compared > 0);
    }
    #[test]
    fn boards_and_sheets_saved_at_once_are_tagged_each() {
        let (dir, pcb) = project("(kicad_pcb)");
        let sheets = ["a", "b"].map(|n| dir.path().join(format!("{n}.kicad_sch")));
        sheets.iter().for_each(|s| std::fs::write(s, "(kicad_sch)").unwrap());
        let files = [pcb.clone(), sheets[0].clone(), sheets[1].clone()];
        keep_saved(&files, &Settings::default()).unwrap();
        let (history, _) = history_of(&pcb, &Settings::default()).unwrap();
        let (pcb_at, sch_at) = (history.last_save("pcb").unwrap(), history.last_save("sch").unwrap());
        assert_ne!(pcb_at, sch_at);
        for name in ["a.kicad_pcb", "a.kicad_sch", "b.kicad_sch"] {
            assert!(history.file(sch_at, name).unwrap().is_some(), "{name}");
        }
        assert_eq!(history.snapshots().unwrap().len(), 2, "one for each kind");
    }
    #[test]
    fn backups_that_are_off_or_archives_make_no_history() {
        let (dir, pcb) = project("(kicad_pcb)");
        keep_saved(&[pcb.clone()], &Settings { on: false, ..Default::default() }).unwrap();
        let archives = Settings { archives: true, ..Default::default() };
        keep_unsaved(&pcb, "(kicad_pcb new)".into(), &archives).unwrap();
        let kept = dir.path().join("_autosave-a.kicad_pcb");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "(kicad_pcb new)");
        keep_saved(&[pcb], &archives).unwrap();
        assert!(!kept.exists(), "a save has no use for it");
        assert!(!dir.path().join(".history").exists());
    }
    #[test]
    fn times_are_read_at_a_glance() {
        let says = [0, 59, 60, 7199, 90_000, 400_000].map(|s| ago(1_000_000 - s, 1_000_000));
        assert_eq!(says, ["just now", "just now", "1 min ago", "1 h ago", "1 day ago", "4 days ago"]);
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "local_history/window_tests.rs"]
mod window_tests;
