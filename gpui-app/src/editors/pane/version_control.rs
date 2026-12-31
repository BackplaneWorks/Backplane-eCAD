//! KiCad's Version Control panel: what changed in the project since the last commit, committing it, branches, and
//! getting and sending changes. Git does the work beside the window; see `version_control/git.rs`.
#[path = "version_control/git.rs"]
mod git;

use super::compare_file::{CompareKind, build_compare_pages, diff_sexpr_documents};
use super::*;
use crate::editors::sexpr;
use crate::engine::resolution::{Kind as LineKind, Page, Part};
use git::{Change, Item, Logged, Message, Refused, Repo, SignIn, Status};
use gpui::uniform_list;
use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
use ui::{Icon, icon, tooltip};

const HEIGHT: f32 = 230.;
/// Git's tools show this much of a summary in a line.
const SUMMARY: usize = 72;

pub(super) struct Panel {
    /// The project's folder.
    dir: PathBuf,
    found: Option<Result<Option<(Repo, Status)>, String>>,
    /// Files that are ticked although they would not be, and the other way round.
    turned: HashSet<String>,
    chosen: Option<String>,
    /// What git is at, and how to stop it where that can be done.
    busy: Option<(&'static str, Option<Arc<AtomicBool>>)>,
    said: Option<String>,
    log: Option<Vec<Logged>>,
    /// A message that was written and not used, or taken back with its commit.
    draft: String,
    sign_in: Option<SignIn>,
    looking: bool,
    /// How many things git was asked to do.
    steps: u64,
}
/// What the panel asks for in the prompt.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Question {
    Message { amend: bool, push: bool, count: usize, recent: Vec<String> },
    Branch { all: Vec<String> },
    AuthorName,
    AuthorMail { name: String },
    SignName { then: Transfer },
    SignWord { name: String, then: Transfer },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Transfer {
    Get,
    Push,
}
impl Question {
    pub fn title(&self, value: &str) -> String {
        match self {
            Self::Message { amend, push, count, .. } => {
                let what = match (amend, count) {
                    (true, 0) => "Amend the message of the last commit".to_owned(),
                    (true, n) => format!("Amend the last commit with {}", files(*n)),
                    (false, n) => format!("Commit {}", files(*n)),
                };
                let long = value.lines().next().unwrap_or_default().chars().count();
                format!("{what}{}. The first line is the summary ({long}/{SUMMARY}). Shift+Enter starts a new line", if *push { " and push" } else { "" })
            }
            Self::Branch { .. } => "Branch to switch to, or the name of a new one".into(),
            Self::AuthorName => "Your name in this project's commits".into(),
            Self::AuthorMail { .. } => "Your e-mail address in this project's commits".into(),
            Self::SignName { .. } => "User name for the remote".into(),
            Self::SignWord { name, .. } => format!("Password or access token of {name}, for as long as this panel is open"),
        }
    }
    pub fn choices(&self) -> Vec<String> {
        match self {
            Self::Message { recent, .. } => recent.clone(),
            Self::Branch { all } => all.clone(),
            _ => vec![],
        }
    }
    /// It may have several lines.
    pub fn is_long(&self) -> bool {
        matches!(self, Self::Message { .. })
    }
    pub fn is_secret(&self) -> bool {
        matches!(self, Self::SignWord { .. })
    }
}
fn files(n: usize) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}
/// New files that are no design may be anything, so the person ticks those.
fn at_first(item: &Item) -> bool {
    item.tracked || item.path.rsplit('.').next().is_some_and(|e| e.starts_with("kicad_")) || item.path.ends_with("-lib-table") || item.path.ends_with(".gitignore")
}
fn ticked(items: &[Item], turned: &HashSet<String>) -> Vec<Item> {
    items.iter().filter(|i| at_first(i) != turned.contains(&i.path)).cloned().collect()
}
/// Drawings are compared by what is in them.
fn drawing(path: &str) -> Option<CompareKind> {
    [CompareKind::Board, CompareKind::Schematic, CompareKind::SymbolLibrary].into_iter().find(|k| path.rsplit('.').next() == Some(k.extension()))
}
fn text_page(title: &str, text: &str) -> Page {
    const MOST: usize = 4000;
    let mut lines: Vec<_> = text.lines().take(MOST).map(|l| match l {
        "" => (LineKind::Gap, String::new()),
        l if l.starts_with("@@") || l.starts_with("diff ") => (LineKind::Head, l.to_owned()),
        l => (LineKind::Text, l.to_owned()),
    }).collect();
    if text.lines().nth(MOST).is_some() {
        lines.push((LineKind::Result, format!("Only the first {MOST} lines are shown")));
    }
    Page { title: title.into(), parts: vec![Part { name: String::new(), lines }] }
}
/// The file as it is now beside an older text of it.
fn drawing_pages(kind: CompareKind, file: &Path, old: Option<&[u8]>, of: &str) -> Result<Vec<Page>, String> {
    let now = if file.is_file() { crate::engine::text_of(file)? } else { format!("({})", kind.root_key()) };
    let old = old.map_or_else(|| format!("({})", kind.root_key()), |b| String::from_utf8_lossy(b).into_owned());
    let read = |t: &str| sexpr::parse(t).map_err(|e| format!("Cannot parse {}: {e:?}", file.display()));
    Ok(build_compare_pages(kind, file, Path::new(of), &diff_sexpr_documents(kind, &read(&now)?, &read(&old)?)))
}

#[derive(Clone, Debug, PartialEq)]
enum Press {
    Close,
    Tick(String),
    All(bool),
    Choose(String),
    Show(String),
    Commit { amend: bool, push: bool },
    Undo,
    Get,
    Push,
    Branch,
    Author,
    History,
    Logged(String),
    Discard,
    Ignore { all: bool },
    Make,
    Abandon,
    Resolve,
    Stop,
}

impl KicadBloodPane {
    pub(super) fn toggle_version_control(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        if self.version_control.take().is_some_and(|p| { if let Some((_, Some(stop))) = &p.busy { stop.store(true, Ordering::Relaxed) } true }) {
            return Ok(());
        }
        let file = self.sheet()?.doc.path().to_owned();
        let dir = local_history::repo::Project::of(&file).map(|p| p.dir().to_owned()).or_else(|| file.parent().map(Path::to_owned)).ok_or("Save the design first")?;
        self.version_control = Some(Panel { dir, found: None, turned: HashSet::new(), chosen: None, busy: None, said: None, log: None, draft: String::new(), sign_in: None, looking: false, steps: 0 });
        self.look_at_repo(cx);
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(3)).await;
                if !this.update(cx, |this, cx| { this.look_at_repo(cx); this.version_control.is_some() }).unwrap_or(false) {
                    return;
                }
            }
        })
        .detach();
        Ok(())
    }
    fn look_at_repo(&mut self, cx: &mut Context<Self>) {
        let Some(panel) = self.version_control.as_mut().filter(|p| p.busy.is_none() && !p.looking) else { return };
        panel.looking = true;
        let dir = panel.dir.clone();
        let asked = (dir.clone(), panel.steps);
        let work = cx.background_executor().spawn(async move { Repo::of(&dir)?.map(|r| r.status().map(|s| (r, s))).transpose() });
        cx.spawn(async move |this, cx| {
            let found = work.await;
            let _ = this.update(cx, |this, cx| {
                let Some(panel) = this.version_control.as_mut().filter(|p| p.dir == asked.0) else { return };
                panel.looking = false;
                // Something was done since: what it left is known already, and this is from before it.
                if panel.steps == asked.1 && panel.found.as_ref() != Some(&found) {
                    panel.found = Some(found);
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// Has git do something beside the window. Only one thing at a time, and the panel shows what.
    fn with_repo<T: Send + 'static>(&mut self, what: &'static str, stop: Option<Arc<AtomicBool>>, cx: &mut Context<Self>, work: impl FnOnce(&Repo) -> T + Send + 'static, then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static) {
        let Some(panel) = self.version_control.as_mut() else { return };
        if panel.busy.is_some() {
            panel.said = Some("Git is still at work".into());
            return;
        }
        let Some(Ok(Some((repo, _)))) = &panel.found else { return };
        let (repo, dir) = (repo.clone(), panel.dir.clone());
        (panel.busy, panel.said) = (Some((what, stop)), None);
        panel.steps += 1;
        // What it leaves is looked at before anything else can be asked for.
        let work = cx.background_executor().spawn(async move {
            let done = work(&repo);
            let left = repo.status().map(|s| Some((repo, s)));
            (done, left)
        });
        cx.spawn(async move |this, cx| {
            let (done, left) = work.await;
            let Some(window) = this.update(cx, |_, cx| cx.active_window().or_else(|| cx.windows().first().copied())).ok().flatten() else { return };
            let _ = window.update(cx, |_, window, cx| {
                this.update(cx, |this, cx| {
                    if let Some(panel) = this.version_control.as_mut().filter(|p| p.dir == dir) {
                        panel.busy = None;
                        panel.found = Some(left);
                        then(this, done, window, cx);
                        this.look_at_repo(cx);
                        cx.notify();
                    }
                })
            });
        })
        .detach();
    }
    fn vc_say(&mut self, text: impl Into<String>) {
        if let Some(panel) = &mut self.version_control {
            panel.said = Some(text.into());
        }
    }
    fn vc_status(&self) -> Option<&(Repo, Status)> {
        match self.version_control.as_ref()?.found.as_ref()? {
            Ok(found) => found.as_ref(),
            Err(_) => None,
        }
    }
    fn vc_item(&self) -> Option<Item> {
        let chosen = self.version_control.as_ref()?.chosen.as_ref()?;
        self.vc_status()?.1.items.iter().find(|i| i.path == *chosen).cloned()
    }
    /// Files of this project that an editor has unsaved changes of.
    fn vc_unsaved(&mut self, cx: &mut Context<Self>) -> Vec<PathBuf> {
        let dir = self.version_control.as_ref().map(|p| p.dir.clone()).unwrap_or_default();
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        let dir = real(&dir);
        self.unsaved(cx).into_iter().filter(|f| real(f).starts_with(&dir)).collect()
    }

    fn vc_press(&mut self, press: Press, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(panel) = self.version_control.as_mut() else { return };
        match press {
            Press::Close => {
                let done = self.toggle_version_control(cx);
                self.say(done);
            }
            Press::Stop => {
                if let Some((_, Some(stop))) = &panel.busy {
                    stop.store(true, Ordering::Relaxed);
                }
            }
            Press::Tick(path) => {
                if !panel.turned.remove(&path) {
                    panel.turned.insert(path);
                }
            }
            Press::All(on) => {
                let items = self.vc_status().map(|s| s.1.items.clone()).unwrap_or_default();
                if let Some(panel) = &mut self.version_control {
                    panel.turned = items.into_iter().filter(|i| at_first(i) != on).map(|i| i.path).collect();
                }
            }
            Press::Choose(path) => panel.chosen = Some(path),
            Press::Show(path) => {
                panel.chosen = Some(path);
                self.vc_show(cx);
            }
            Press::Commit { amend, push } => self.vc_commit(amend, push, window, cx),
            Press::Undo => {
                let Some(head) = self.vc_status().and_then(|s| s.1.head.clone()) else { return self.vc_say("This branch has no commit to undo.") };
                self.with_repo("Undoing the last commit…", None, cx, move |r| r.undo(&head), |this, done, _, _| match done {
                    Ok(message) => {
                        if let Some(panel) = &mut this.version_control {
                            if panel.draft.trim().is_empty() {
                                panel.draft = message;
                            }
                            panel.log = None;
                        }
                        this.vc_say("Undid the last commit. Its changes are back in the list, ready to commit again.");
                    }
                    Err(e) => this.vc_say(e),
                });
            }
            Press::Get => self.vc_transfer(Transfer::Get, false, cx),
            Press::Push => self.vc_transfer(Transfer::Push, false, cx),
            Press::Branch => self.with_repo("Reading the branches…", None, cx, |r| r.branches(), |this, done, _, _| match done {
                Ok(all) => this.ask(Ask::VersionControl(Question::Branch { all }), ""),
                Err(e) => this.vc_say(e),
            }),
            Press::Author => self.with_repo("Reading author…", None, cx, |r| r.author(), |this, done, _, _| {
                let name = done.ok().flatten().map(|a| a.0).unwrap_or_default();
                this.ask(Ask::VersionControl(Question::AuthorName), name);
            }),
            Press::History => {
                if panel.log.take().is_none() {
                    self.with_repo("Reading the history…", None, cx, |r| r.log(None, 500), |this, done, _, _| match done {
                        Ok(log) => {
                            if let Some(panel) = &mut this.version_control {
                                panel.log = Some(log);
                            }
                        }
                        Err(e) => this.vc_say(e),
                    });
                }
            }
            Press::Logged(id) => self.vc_logged(id, cx),
            Press::Discard => self.vc_discard(window, cx),
            Press::Ignore { all } => {
                let Some(item) = self.vc_item() else { return };
                self.with_repo("Ignoring…", None, cx, move |r| r.ignore(&item, all), |this, done, _, _| if let Err(e) = done { this.vc_say(e) });
            }
            Press::Make => {
                let dir = panel.dir.clone();
                match Repo::make(&dir) {
                    Ok(_) => self.vc_say("This project is under version control now. Commit to keep its first version"),
                    Err(e) => self.vc_say(e),
                }
                self.look_at_repo(cx);
            }
            Press::Abandon => self.vc_abandon(window, cx),
            Press::Resolve => self.with_repo("Reading the conflicts…", None, cx, |r| r.conflicts(), |this, done, window, cx| match done {
                Ok(all) => this.vc_settle(all, false, window, cx),
                Err(e) => this.vc_say(e),
            }),
        }
    }
    fn vc_commit(&mut self, amend: bool, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.vc_unsaved(cx);
        if unsaved.is_empty() {
            return self.vc_ask_message(amend, push, cx);
        }
        let answer = window.prompt(gpui::PromptLevel::Warning, "Save the open editors before committing?", Some(&format!("These have unsaved changes:\n{}", unsaved.iter().map(|f| f.file_name().unwrap_or_default().to_string_lossy()).collect::<Vec<_>>().join("\n"))), &["Save and Commit", "Commit What Is Saved", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await.unwrap_or(2);
            let _ = this.update(cx, |this, cx| {
                let saved = if answer == 0 { this.save_all(cx) } else { Ok(()) };
                match saved {
                    Err(e) => this.vc_say(e),
                    Ok(()) if answer < 2 => this.vc_ask_message(amend, push, cx),
                    Ok(()) => {}
                }
                this.sync();
                cx.notify();
            });
        })
        .detach();
    }
    fn vc_ask_message(&mut self, amend: bool, push: bool, cx: &mut Context<Self>) {
        let turned = self.version_control.as_ref().map(|p| p.turned.clone()).unwrap_or_default();
        self.with_repo("Checking changes…", None, cx, move |r| {
            let count = ticked(&r.status()?.items, &turned).len();
            let last = if amend { r.message()? } else { String::new() };
            let mut recent: Vec<String> = vec![];
            for l in r.log(None, 20)? {
                if !recent.contains(&l.summary) {
                    recent.push(l.summary);
                }
            }
            Ok::<_, String>((count, last, recent, r.author()?.is_some()))
        }, move |this, done, _, _| match done {
            Err(e) => this.vc_say(e),
            Ok((_, _, _, false)) => {
                this.vc_say("Git does not know yet whose commits these are. Enter your name and address, then commit");
                this.ask(Ask::VersionControl(Question::AuthorName), "");
            }
            Ok((0, ..)) if !amend && this.vc_status().is_none_or(|s| s.1.under.is_none()) => this.vc_say("Tick a file to commit it."),
            Ok((count, last, recent, _)) => {
                let draft = this.version_control.as_ref().map(|p| p.draft.clone()).unwrap_or_default();
                this.ask(Ask::VersionControl(Question::Message { amend, push, count, recent }), if amend { last } else { draft });
            }
        });
    }
    /// The person has answered in the prompt.
    pub(super) fn vc_answer(&mut self, question: Question, value: String, cx: &mut Context<Self>) {
        match question {
            Question::Message { amend, push, .. } => {
                let Some(panel) = &mut self.version_control else { return };
                panel.draft = value.clone();
                let (turned, message) = (panel.turned.clone(), Message { text: value, amend });
                let head = self.vc_status().and_then(|s| s.1.head.clone());
                self.with_repo("Committing…", None, cx, move |r| r.commit(&ticked(&r.status()?.items, &turned), &message, head.as_deref()), move |this, done, _, cx| match done {
                    Err(e) => this.vc_say(e),
                    Ok(()) => {
                        if let Some(panel) = &mut this.version_control {
                            panel.draft.clear();
                            panel.turned.clear();
                            panel.log = None;
                        }
                        this.vc_say("Committed locally.");
                        if push {
                            this.vc_transfer(Transfer::Push, true, cx);
                        }
                    }
                });
            }
            Question::Branch { .. } => {
                if value.trim().is_empty() {
                    return;
                }
                let unsaved = self.vc_unsaved(cx);
                if !unsaved.is_empty() {
                    return self.vc_say("The open editors have unsaved changes. Save or revert them before switching branches");
                }
                let name = value.trim().to_owned();
                let shown = name.clone();
                self.with_repo("Switching…", None, cx, move |r| r.switch(&name), move |this, done, _, _| {
                    if let Some(panel) = &mut this.version_control {
                        panel.log = None;
                    }
                    this.vc_say(match done {
                        Ok(true) => format!("Made branch {shown} and switched to it"),
                        Ok(false) => format!("Switched to {shown}"),
                        Err(e) => e,
                    });
                });
            }
            Question::AuthorName if value.trim().is_empty() => self.vc_say("Commits need a name"),
            Question::AuthorName => self.ask(Ask::VersionControl(Question::AuthorMail { name: value.trim().into() }), ""),
            Question::AuthorMail { name } => {
                let mail = value.trim().to_owned();
                if !mail.contains('@') {
                    self.vc_say(format!("{mail} is no e-mail address"));
                    return self.ask(Ask::VersionControl(Question::AuthorMail { name }), mail);
                }
                self.with_repo("Setting author…", None, cx, move |r| r.set_author(&name, &mail), |this, done, _, _| this.vc_say(done.map_or_else(|e| e, |()| "Your name and address are set for this project".into())));
            }
            Question::SignName { then } => {
                if !value.trim().is_empty() {
                    self.ask(Ask::VersionControl(Question::SignWord { name: value.trim().into(), then }), "");
                }
            }
            Question::SignWord { name, then } => {
                if let Some(panel) = &mut self.version_control {
                    panel.sign_in = Some(SignIn { name, password: value });
                }
                self.vc_transfer(then, false, cx);
            }
        }
    }
    /// `committed`: right after a commit, which has to be told of whatever becomes of the push.
    fn vc_transfer(&mut self, which: Transfer, committed: bool, cx: &mut Context<Self>) {
        if which == Transfer::Get && !self.vc_unsaved(cx).is_empty() {
            return self.vc_say("The open editors have unsaved changes. Save or revert them before getting changes");
        }
        let Some(panel) = &self.version_control else { return };
        let (sign_in, stop) = (panel.sign_in.clone(), Arc::new(AtomicBool::new(false)));
        let tried = sign_in.is_some();
        let what = if which == Transfer::Get { "Getting changes…" } else { "Pushing…" };
        self.with_repo(what, Some(stop.clone()), cx, move |r| match which {
            Transfer::Get => r.pull(sign_in.as_ref(), &stop).map(|new| if new { "Changes received." } else { "There is nothing new on the remote" }),
            Transfer::Push => r.push(sign_in.as_ref(), &stop).map(|()| "Pushed to remote."),
        }, move |this, done, window, cx| {
            let before = if committed { "Committed locally. " } else { "" };
            if let Some(panel) = &mut this.version_control {
                panel.log = None;
            }
            match done {
                Ok(say) => this.vc_say(say),
                Err(Refused::Cancelled) => this.vc_say(format!("{before}Cancelled.")),
                Err(Refused::Behind) => this.vc_say(format!("{before}Someone else pushed changes first. Get Changes, then push again")),
                Err(Refused::SignIn) => {
                    if let Some(panel) = &mut this.version_control {
                        panel.sign_in = None;
                    }
                    this.vc_say(format!("{before}{}", if tried { "The remote did not take that name and password" } else { "The remote wants you to sign in" }));
                    this.ask(Ask::VersionControl(Question::SignName { then: which }), "");
                }
                Err(Refused::Conflicts(all)) => this.vc_settle(all, true, window, cx),
                Err(Refused::Other(e)) => this.vc_say(format!("{before}{e}")),
            }
        });
    }
    /// Asks which version of each file is to stay. `fresh`: the merge began just now, so giving up takes it back.
    fn vc_settle(&mut self, all: Vec<String>, fresh: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(path) = all.first().cloned() else { return };
        let detail = format!("{} left to decide. The other version stays in git's history.", files(all.len()));
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("'{path}' was changed both here and on the remote. Which version is to stay?"), Some(&detail), &["Remote Version", "My Version", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await.unwrap_or(2);
            let _ = this.update_in(cx, |this, _, cx| {
                if answer > 1 {
                    if !fresh {
                        return;
                    }
                    let Some(under) = this.vc_status().map(|s| s.0.clone()).and_then(|r| r.status().ok()?.under) else { return };
                    return this.with_repo("Going back…", None, cx, move |r| r.abandon(under), |this, done, _, _| this.vc_say(done.map_or_else(|e| e, |()| "Getting changes was cancelled. Your files are unchanged.".into())));
                }
                this.with_repo("Merging…", None, cx, move |r| r.settle(&path, answer == 0).and_then(|done| Ok((done, r.conflicts()?))), move |this, done, window, cx| match done {
                    Ok((true, _)) => this.vc_say("Changes merged."),
                    Ok((false, left)) => this.vc_settle(left, fresh, window, cx),
                    Err(e) => this.vc_say(e),
                });
            });
        })
        .detach();
    }
    fn vc_abandon(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(under) = self.vc_status().and_then(|s| s.1.under) else { return };
        if !self.vc_unsaved(cx).is_empty() {
            return self.vc_say("The open editors have unsaved changes. Save or revert them first");
        }
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("Abandon the {} and go back to the last commit?", under.name()), Some("What was decided about conflicts is lost."), &["Abandon", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.unwrap_or(1) == 0 {
                let _ = this.update_in(cx, |this, _, cx| {
                    this.with_repo("Going back…", None, cx, move |r| r.abandon(under), |this, done, _, _| this.vc_say(done.map_or_else(|e| e, |()| "Back at the last commit.".into())));
                });
            }
        })
        .detach();
    }
    fn vc_discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(item), Some(top)) = (self.vc_item(), self.vc_status().map(|s| s.0.top.clone())) else { return };
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        if self.vc_unsaved(cx).iter().any(|f| real(f) == real(&top.join(&item.path))) {
            return self.vc_say("An editor has unsaved changes of it. Save or revert them before discarding");
        }
        let ask = if item.tracked { format!("Throw away the changes to '{}'?", item.path) } else { format!("Remove '{}'?", item.path) };
        let answer = window.prompt(gpui::PromptLevel::Warning, &ask, Some("A copy is kept in the repository's backplane-discarded folder."), &[if item.tracked { "Discard" } else { "Remove" }, "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.unwrap_or(1) == 0 {
                let _ = this.update_in(cx, |this, _, cx| {
                    let at = local_history::now();
                    this.with_repo("Discarding…", None, cx, move |r| r.discard(&item, at), |this, done, _, _| this.vc_say(match done {
                        Ok(Some(kept)) => format!("Discarded. A copy is at {}", kept.display()),
                        Ok(None) => "The file is back".into(),
                        Err(e) => e,
                    }));
                });
            }
        })
        .detach();
    }
    fn vc_show(&mut self, cx: &mut Context<Self>) {
        let Some(item) = self.vc_item() else { return };
        self.with_repo("Reading the changes…", None, cx, move |r| match drawing(&item.path) {
            Some(kind) => {
                let old = r.committed(item.from.as_deref().unwrap_or(&item.path))?;
                drawing_pages(kind, &r.top.join(&item.path), old.as_deref(), "Last commit")
            }
            None => r.diff(&item).map(|d| vec![text_page(&item.path, if d.is_empty() { "Only its properties changed" } else { &d })]),
        }, |this, done: Result<Vec<Page>, String>, _, _| match done {
            Ok(pages) => this.resolution = Some(resolution::Report::static_report("Changes Since the Last Commit", pages)),
            Err(e) => this.vc_say(e),
        });
    }
    /// What a commit was, and how the open drawing differs from it.
    fn vc_logged(&mut self, id: String, cx: &mut Context<Self>) {
        let open = self.sheet().map(|s| s.doc.path().to_owned()).ok();
        self.with_repo("Reading the commit…", None, cx, move |r| {
            let mut pages = vec![text_page("Commit", &r.about(&id)?)];
            let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
            if let Some(file) = open && let Ok(inside) = real(&file).strip_prefix(real(&r.top)) {
                let path = inside.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
                if let Some(kind) = drawing(&path) && let Some(old) = r.at(&id, &path)? {
                    for mut page in drawing_pages(kind, &file, Some(&old), &format!("Commit {}", &id[..8.min(id.len())]))? {
                        page.title = "Open Drawing Since Then".into();
                        pages.push(page);
                    }
                }
            }
            Ok::<_, String>(pages)
        }, |this, done, _, _| match done {
            Ok(pages) => this.resolution = Some(resolution::Report::static_report("Project History", pages)),
            Err(e) => this.vc_say(e),
        });
    }
}

#[cfg(test)]
impl KicadBloodPane {
    /// Whether there is a repository, the files it lists and what the panel says.
    pub(super) fn vc_seen(&self) -> (Option<String>, Vec<String>, Option<String>) {
        let Some(panel) = &self.version_control else { return (None, vec![], None) };
        let found = panel.found.as_ref().map(|f| match f { Err(e) => e.clone(), Ok(None) => "none".into(), Ok(Some(_)) => "found".into() });
        (found, self.vc_status().map(|s| s.1.items.iter().map(|i| i.path.clone()).collect()).unwrap_or_default(), panel.said.clone())
    }
    pub(super) fn vc_press_named(&mut self, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        let press = match what {
            "make" => Press::Make,
            "commit" => Press::Commit { amend: false, push: false },
            "commit and push" => Press::Commit { amend: false, push: true },
            "history" => Press::History,
            "amend" => Press::Commit { amend: true, push: false },
            "undo" => Press::Undo,
            "get" => Press::Get,
            "push" => Press::Push,
            "branch" => Press::Branch,
            "resolve" => Press::Resolve,
            "abandon" => Press::Abandon,
            "discard" => Press::Discard,
            "ignore" => Press::Ignore { all: false },
            other if other.starts_with("choose ") => Press::Choose(other["choose ".len()..].into()),
            other if other.starts_with("logged ") => Press::Logged(other["logged ".len()..].into()),
            other => Press::Show(other.strip_prefix("show ").unwrap().into()),
        };
        self.vc_press(press, window, cx);
    }
}

pub(super) fn render(panel: &Panel, t: &Theme, cx: &mut Context<KicadBloodPane>) -> impl IntoElement + use<> {
    let t = *t;
    let idle = panel.busy.is_none();
    let press = |p: Press| cx.listener(move |this, _: &MouseDownEvent, window, cx| this.vc_press(p.clone(), window, cx));
    let button = |id: &'static str, label: String, hint: &'static str, able: bool, p: Press| {
        div().id(id).h(px(22.)).px_2().flex().items_center().flex_shrink_0().whitespace_nowrap().text_size(px(11.)).bg(t.bg()).border_1().border_color(t.line())
            .text_color(if able { t.text() } else { t.faint() }).tooltip(tooltip(hint, None, t)).child(SharedString::from(label))
            .when(able, |d| d.cursor_pointer().hover(move |s| s.bg(t.hover())).on_mouse_down(MouseButton::Left, press(p)))
    };
    let status = match &panel.found { Some(Ok(Some((_, s)))) => Some(s), _ => None };
    let picked = status.map_or(0, |s| ticked(&s.items, &panel.turned).len());
    let bar = || div().flex().flex_wrap().items_center().gap_1().px_2().py_1().flex_shrink_0().border_b_1().border_color(t.line()).bg(t.raise());
    let mut top = bar().child(icon(Icon::Layers).size(px(13.)).text_color(t.accent())).child(div().px_1().text_size(px(11.)).text_color(t.text()).child("Version Control"));
    if let Some(s) = status {
        let (whole, on_branch) = (s.under.is_none(), s.branch.is_some());
        let mine = s.ahead > 0 || s.upstream.is_none() && s.head.is_some();
        top = top
            .child(button("vc-branch", s.branch.clone().unwrap_or_else(|| "No branch".into()), "Switch to another branch, or make one", idle && whole, Press::Branch))
            .child(button("vc-commit", format!("Commit {picked}…"), "Commit the ticked files", idle && (picked > 0 || !whole), Press::Commit { amend: false, push: false }))
            .child(button("vc-commit-push", "Commit and Push…".into(), "Commit the ticked files and send them to the remote", idle && picked > 0 && whole && on_branch && s.remote, Press::Commit { amend: false, push: true }))
            .child(button("vc-amend", "Amend…".into(), "Add the ticked files to the last commit, or change its message", idle && whole && on_branch && s.head.is_some() && mine, Press::Commit { amend: true, push: false }))
            .child(button("vc-undo", "Undo Commit".into(), "Take the last commit back. Its changes stay", idle && whole && on_branch && s.head.is_some() && mine, Press::Undo))
            .child(div().w(px(8.)))
            .child(button("vc-get", if s.behind > 0 { format!("Get Changes ({})", s.behind) } else { "Get Changes".into() }, "Get what others have pushed, and merge it", idle && whole && on_branch && s.remote, Press::Get))
            .child(button("vc-push", if s.ahead > 0 { format!("Push ({})", s.ahead) } else { "Push".into() }, "Send your commits to the remote", idle && whole && on_branch && s.remote && mine, Press::Push))
            .child(div().w(px(8.)))
            .child(button("vc-history", if panel.log.is_some() { "Changes".into() } else { "History".into() }, "The commits made to this project, or what changed since the last one", idle, Press::History))
            .child(button("vc-author", "Set Author…".into(), "Your name and address in this project's commits", idle, Press::Author));
        if let Some(under) = s.under {
            let conflicts = s.items.iter().any(|i| i.change == Change::Conflict);
            top = top.when(conflicts, |d| d.child(button("vc-resolve", "Resolve Conflicts…".into(), "Decide which version of each file stays", idle, Press::Resolve)))
                .child(button("vc-abandon", format!("Abandon {}", under.name()), "Go back to the last commit", idle, Press::Abandon));
        }
    }
    if let Some((_, Some(_))) = &panel.busy {
        top = top.child(button("vc-stop", "Cancel".into(), "Stop this", true, Press::Stop));
    }
    top = top.child(div().flex_1()).child(div().id("vc-close").p(px(3.)).cursor_pointer().hover(move |s| s.bg(t.hover())).tooltip(tooltip("Close", None, t)).on_mouse_down(MouseButton::Left, press(Press::Close)).child(icon(Icon::Close).size(px(13.)).text_color(t.dim())));

    let note = |text: String, color| div().px_3().py_2().text_size(px(11.)).text_color(color).child(SharedString::from(text));
    let row = move |id: usize| div().id(id).w_full().h(px(22.)).px_2().gap_2().flex().items_center().text_size(px(11.)).cursor_pointer();
    let this = cx.entity();
    let on = move |p: Press| {
        let this = this.clone();
        move |_: &MouseDownEvent, window: &mut Window, cx: &mut App| this.update(cx, |pane, cx| pane.vc_press(p.clone(), window, cx))
    };
    let body = div().flex_1().min_h_0().flex().flex_col();
    let body = match (&panel.found, &panel.log) {
        (None, _) => body.child(note("Checking changes…".into(), t.dim())),
        (Some(Err(e)), _) => body.child(note(e.clone(), t.warn())),
        (Some(Ok(None)), _) => body.child(note("This project is not under version control.".into(), t.dim())).child(div().px_3().flex().child(button("vc-make", "Start Version Control".into(), "Make a git repository in the project's folder", idle, Press::Make))),
        (Some(Ok(Some(_))), Some(log)) if log.is_empty() => body.child(note("No commits yet".into(), t.dim())),
        (Some(Ok(Some(_))), Some(log)) => {
            let (log, now) = (log.clone(), local_history::now());
            body.child(uniform_list("vc-log", log.len(), move |range, _, _| range.map(|i| {
                let l = &log[i];
                row(i).hover(move |s| s.bg(t.hover())).on_mouse_down(MouseButton::Left, on(Press::Logged(l.id.clone())))
                    .child(div().w(px(64.)).flex_shrink_0().text_color(t.faint()).child(SharedString::from(l.id.chars().take(8).collect::<String>())))
                    .child(div().flex_1().min_w_0().truncate().text_color(t.text()).child(SharedString::from(l.summary.clone())))
                    .child(div().flex_shrink_0().text_color(t.dim()).child(SharedString::from(format!("{}, {}", l.by, local_history::ago(l.at, now)))))
            }).collect::<Vec<_>>()).flex_1().min_h_0())
        }
        (Some(Ok(Some((_, s)))), None) => {
            let mut body = body;
            if s.branch.is_none() && s.under.is_none() {
                body = body.child(note("This project is showing an old snapshot rather than a branch. Switch to a branch to commit".into(), t.warn()));
            }
            if let Some(under) = s.under {
                body = body.child(note(format!("This project is in the middle of a {}. Resolve its conflicts and commit, or abandon it", under.name()), t.warn()));
            }
            if s.items.is_empty() {
                body.child(note(if s.ahead > 0 { "Committed changes are waiting to be pushed." } else { "No changes" }.into(), t.dim()))
            } else {
                let items = s.items.clone();
                let (turned, chosen) = (panel.turned.clone(), panel.chosen.clone());
                let one = panel.chosen.as_ref().and_then(|c| s.items.iter().find(|i| i.path == *c));
                let ending = one.and_then(|i| Path::new(&i.path).extension()).map(|e| e.to_string_lossy().into_owned());
                let new = one.is_some_and(|i| !i.tracked);
                body.child(div().flex().items_center().gap_1().px_2().py_1().flex_shrink_0()
                        .child(div().text_size(px(11.)).text_color(t.dim()).pr_2().child(SharedString::from(format!("Changes to Commit ({picked} of {})", items.len()))))
                        .child(button("vc-all", "All".into(), "Tick every file", idle, Press::All(true)))
                        .child(button("vc-none", "None".into(), "Tick no file", idle, Press::All(false)))
                        .child(div().w(px(8.)))
                        .child(button("vc-show", "Show Changes".into(), "What changed in the picked file. A double click shows it too", idle && one.is_some(), Press::Show(panel.chosen.clone().unwrap_or_default())))
                        .child(button("vc-discard", "Discard…".into(), "Go back to the version of the last commit", idle && one.is_some(), Press::Discard))
                        .child(button("vc-ignore", "Ignore File".into(), "Never list this file again", idle && new, Press::Ignore { all: false }))
                        .when_some(ending.filter(|_| new), |d, e| d.child(button("vc-ignore-all", format!("Ignore All .{e}"), "Never list files with this ending again", idle, Press::Ignore { all: true }))))
                    .child(uniform_list("vc-files", items.len(), move |range, _, _| range.map(|i| {
                        let item = &items[i];
                        let yes = at_first(item) != turned.contains(&item.path);
                        let color = match item.change { Change::Added => t.ok(), Change::Deleted | Change::Conflict => t.danger(), _ => t.accent() };
                        let (pick, show) = (on(Press::Choose(item.path.clone())), on(Press::Show(item.path.clone())));
                        row(i).bg(if chosen.as_ref() == Some(&item.path) { t.active() } else { t.panel() }).hover(move |s| s.bg(t.hover()))
                            .on_mouse_down(MouseButton::Left, move |e: &MouseDownEvent, window, cx| if e.click_count > 1 { show(e, window, cx) } else { pick(e, window, cx) })
                            .child({
                                let tick = on(Press::Tick(item.path.clone()));
                                div().id(("vc-tick", i)).size(px(13.)).flex_shrink_0().border_1().border_color(t.rule()).when(yes, |d| d.bg(t.accent()))
                                    .on_mouse_down(MouseButton::Left, move |e, window, cx| { cx.stop_propagation(); tick(e, window, cx) })
                            })
                            .child(div().w(px(12.)).flex_shrink_0().text_color(color).child(item.change.letter()))
                            .child(div().flex_1().min_w_0().truncate().text_color(t.text()).child(SharedString::from(match &item.from { Some(from) => format!("{from} → {}", item.path), None => item.path.clone() })))
                    }).collect::<Vec<_>>()).flex_1().min_h_0())
            }
        }
    };
    let said = panel.busy.as_ref().map(|b| b.0.to_owned()).or_else(|| panel.said.clone());
    div().w_full().h(px(HEIGHT)).flex().flex_col().flex_shrink_0().occlude().bg(t.panel()).border_t_1().border_color(t.rule()).child(top).child(body)
        .when_some(said, |d, text| d.child(div().px_2().py_1().flex_shrink_0().border_t_1().border_color(t.line()).text_size(px(11.)).text_color(t.dim()).child(SharedString::from(text))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn designs_are_ticked_and_other_new_files_wait() {
        let item = |path: &str, tracked| Item { path: path.into(), from: None, change: Change::Modified, tracked };
        let all = [item("a.kicad_pcb", false), item("notes.txt", true), item("secret.env", false), item("fp-lib-table", false)];
        let names = |turned: &[&str]| ticked(&all, &turned.iter().map(|t| t.to_string()).collect()).into_iter().map(|i| i.path).collect::<Vec<_>>();
        assert_eq!(names(&[]), ["a.kicad_pcb", "notes.txt", "fp-lib-table"]);
        assert_eq!(names(&["a.kicad_pcb", "secret.env"]), ["notes.txt", "secret.env", "fp-lib-table"]);
    }
    #[test]
    fn the_summary_is_counted_and_the_password_hidden() {
        let q = Question::Message { amend: false, push: true, count: 1, recent: vec![] };
        assert!(q.title("Move R1\nmore").starts_with("Commit 1 file and push. The first line is the summary (7/72)"));
        assert!(q.is_long() && !q.is_secret());
        assert!(Question::SignWord { name: "me".into(), then: Transfer::Push }.is_secret());
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[path = "version_control/window_tests.rs"]
mod window_tests;
