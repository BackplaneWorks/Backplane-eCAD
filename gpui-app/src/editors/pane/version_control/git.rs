//! The project's own git repository, by the git that is installed: with the person's sign-in, keys, hooks, large
//! files and signatures as they are set up there.
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

pub type R<T> = Result<T, String>;

/// What is done to a file since the last commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Added,
    Modified,
    Deleted,
    Renamed,
    Conflict,
}
impl Change {
    pub fn letter(self) -> &'static str {
        match self {
            Self::Added => "A",
            Self::Modified => "M",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Conflict => "!",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// From the top of the repository, with forward slashes.
    pub path: String,
    /// What it was called before.
    pub from: Option<String>,
    pub change: Change,
    /// Git knew it before.
    pub tracked: bool,
}
/// Something of git's that was begun and not finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Under {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}
impl Under {
    pub fn name(self) -> &'static str {
        match self {
            Self::Merge => "merge",
            Self::Rebase => "rebase",
            Self::CherryPick => "cherry-pick",
            Self::Revert => "revert",
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// None when an old version is shown and not a branch.
    pub branch: Option<String>,
    /// The last commit.
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub remote: bool,
    pub under: Option<Under>,
    pub items: Vec<Item>,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Logged {
    pub id: String,
    pub summary: String,
    pub by: String,
    pub at: i64,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub text: String,
    pub amend: bool,
}
/// Why getting or sending did not work.
#[derive(Clone, Debug, PartialEq)]
pub enum Refused {
    /// Somebody else has pushed.
    Behind,
    SignIn,
    /// These were changed on both sides.
    Conflicts(Vec<String>),
    Cancelled,
    Other(String),
}
impl From<String> for Refused {
    fn from(e: String) -> Self {
        Self::Other(e)
    }
}
/// A name and password for one request. Git gets them through its environment and they are kept nowhere else.
#[derive(Clone, PartialEq)]
pub struct SignIn {
    pub name: String,
    pub password: String,
}
impl std::fmt::Debug for SignIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SignIn(…)")
    }
}

/// Files that editors make for themselves.
fn passing(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let within = |dir: &dyn Fn(&str) -> bool| path.split('/').rev().skip(1).any(dir);
    name.ends_with(".kicad_prl")
        || name.ends_with(".lck")
        || name.ends_with("~")
        || name.starts_with("_autosave-")
        || name == "fp-info-cache"
        || within(&|d| d == ".history" || d.ends_with("-backups"))
}
const IGNORED: &str = "# Made by the editors for themselves\n*.kicad_prl\n*.lck\n*~\n_autosave-*\nfp-info-cache\n*-backups/\n.history/\n";

#[derive(Clone, Debug, PartialEq)]
pub struct Repo {
    pub top: PathBuf,
    /// The project's folder from there, "" when it is the top.
    pub inside: String,
}

fn command(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).env("LC_ALL", "C").env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true").stdin(Stdio::null());
    // A key with a passphrase is asked for by the agent, never in a terminal nobody sees.
    if std::env::var_os("GIT_SSH_COMMAND").is_none() && std::env::var_os("GIT_SSH").is_none() {
        c.env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes");
    }
    for own in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        c.env_remove(own);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // No console window.
        c.creation_flags(0x0800_0000);
    }
    c
}
fn failed(e: std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "Git is not installed. Version control needs it: https://git-scm.com/downloads".into(),
        _ => format!("Git could not be started: {e}"),
    }
}
/// What git said, short enough to read.
fn said(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("hint:")).collect();
    let at = lines.iter().position(|l| l.starts_with("fatal:") || l.starts_with("error:")).unwrap_or(lines.len().saturating_sub(3));
    lines[at..].iter().take(4).map(|l| l.trim_start_matches("fatal: ").trim_start_matches("error: ")).collect::<Vec<_>>().join(" ")
}
fn finish(mut c: Command, input: Option<&str>) -> R<Vec<u8>> {
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(failed)?;
    if let (Some(text), Some(mut to)) = (input, child.stdin.take()) {
        to.write_all(text.as_bytes()).map_err(|e| format!("Git: {e}"))?;
    }
    let out = child.wait_with_output().map_err(|e| format!("Git: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let why = said(&out.stderr);
    Err(if why.is_empty() { said(&out.stdout) } else { why })
}

impl Repo {
    /// The repository a project is in, or None when it is under none.
    pub fn of(project: &Path) -> R<Option<Self>> {
        let mut c = command(project);
        c.args(["rev-parse", "--show-prefix", "--show-toplevel"]);
        match finish(c, None) {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out).into_owned();
                let (inside, top) = text.split_once('\n').ok_or("Git gave no folder")?;
                Ok(Some(Self { top: PathBuf::from(top.trim_end_matches(['\n', '\r'])), inside: inside.trim_end_matches(['/', '\r']).to_owned() }))
            }
            Err(e) if e.contains("not a git repository") || e.contains("must be run in a work tree") => Ok(None),
            Err(e) if e.contains("dubious ownership") => Err(format!("Git does not trust this folder, for it belongs to another user: {e}")),
            Err(e) => Err(e),
        }
    }
    /// Puts a project under version control.
    pub fn make(project: &Path) -> R<Self> {
        let mut c = command(project);
        c.args(["init", "-q"]);
        finish(c, None)?;
        let ignore = project.join(".gitignore");
        if !ignore.exists() {
            fs::write(&ignore, IGNORED).map_err(|e| format!("{}: {e}", ignore.display()))?;
        }
        Self::of(project)?.ok_or_else(|| "Git made no repository".into())
    }
    fn run(&self, args: &[&str]) -> R<String> {
        self.run_with(args, None)
    }
    fn run_with(&self, args: &[&str], input: Option<&str>) -> R<String> {
        let mut c = command(&self.top);
        c.arg("--literal-pathspecs").args(args);
        finish(c, input).map(|o| String::from_utf8_lossy(&o).into_owned())
    }
    fn place(&self) -> &str {
        if self.inside.is_empty() { "." } else { &self.inside }
    }
    fn own(&self) -> R<PathBuf> {
        Ok(self.top.join(self.run(&["rev-parse", "--absolute-git-dir"])?.trim_end()))
    }
    pub fn status(&self) -> R<Status> {
        let mut c = command(&self.top);
        // Nobody's commit has to wait for a look.
        c.arg("--no-optional-locks").arg("--literal-pathspecs").args(["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all", "--", self.place()]);
        let mut s = parse(&String::from_utf8_lossy(&finish(c, None)?));
        s.remote = !self.run(&["remote"])?.trim().is_empty();
        let own = self.own()?;
        let is = |name: &str| own.join(name).exists();
        s.under = if is("rebase-merge") || is("rebase-apply") {
            Some(Under::Rebase)
        } else if is("MERGE_HEAD") {
            Some(Under::Merge)
        } else if is("CHERRY_PICK_HEAD") {
            Some(Under::CherryPick)
        } else if is("REVERT_HEAD") {
            Some(Under::Revert)
        } else {
            None
        };
        Ok(s)
    }
    /// The text of a file in the last commit.
    pub fn committed(&self, path: &str) -> R<Option<Vec<u8>>> {
        let mut c = command(&self.top);
        c.args(["cat-file", "--filters", &format!("HEAD:{path}")]);
        match finish(c, None) {
            Ok(out) => Ok(Some(out)),
            Err(e) if e.contains("does not exist") || e.contains("exists on disk, but not in") || e.contains("invalid object name") || e.contains("Not a valid object name") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Commits these files as they are on the disk, and nothing else that may be prepared in the index.
    pub fn commit(&self, items: &[Item], message: &Message, expected: Option<&str>) -> R<()> {
        if message.text.trim().is_empty() {
            return Err("Write a summary to commit.".into());
        }
        let now = self.status()?;
        if now.head.as_deref() != expected {
            return Err("The branch or its last commit changed while preparing the commit. Look at the changes again".into());
        }
        // Those outside the project count too, and are not in the list.
        let open = self.conflicts()?;
        if !open.is_empty() {
            return Err(format!("Resolve the conflicts first: {}", open.join(", ")));
        }
        let merging = now.under == Some(Under::Merge);
        if message.amend && (merging || now.under.is_some()) {
            return Err("Finish or abandon the current Git operation before amending a commit.".into());
        }
        if message.amend && self.pushed(&now)? {
            return Err("Only an unpushed commit can be amended.".into());
        }
        if items.is_empty() && !message.amend && !merging {
            return Err("Tick a file to commit it.".into());
        }
        let paths: Vec<&str> = items.iter().flat_map(|i| i.from.as_deref().into_iter().chain([i.path.as_str()])).collect();
        let list = paths.join("\0");
        if merging {
            // What was merged is in the index already. Of the rest only what is ticked goes in: there may be files
            // outside the project that the person has not been shown.
            if !paths.is_empty() {
                self.run_with(&["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(&list))?;
            }
            return self.run_with(&["commit", "-q", "-F", "-"], Some(&message.text)).map(drop);
        }
        let new: Vec<&str> = items.iter().filter(|i| !i.tracked).map(|i| i.path.as_str()).collect();
        if !new.is_empty() {
            self.run_with(&["add", "--intent-to-add", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(&new.join("\0")))?;
        }
        // The message goes by a file, for the names go by the input: a project can have more than a command line holds.
        let mut text = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        text.write_all(message.text.as_bytes()).and_then(|()| text.flush()).map_err(|e| e.to_string())?;
        let file = text.path().to_string_lossy().into_owned();
        let mut args = vec!["commit", "-q", "-F", &file, "--only"];
        if message.amend {
            args.push("--amend");
        }
        let done = if paths.is_empty() { self.run(&args) } else {
            args.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
            self.run_with(&args, Some(&list))
        };
        if done.is_err() && !new.is_empty() {
            // As it was: not yet known to git.
            let _ = self.run_with(&["reset", "-q", "--pathspec-from-file=-", "--pathspec-file-nul"], Some(&new.join("\0")));
        }
        done.map(drop)
    }
    /// Whether the last commit is on a remote branch.
    fn pushed(&self, status: &Status) -> R<bool> {
        match &status.head {
            None => Ok(false),
            Some(head) => Ok(!self.run(&["branch", "-r", "--contains", head])?.trim().is_empty()),
        }
    }
    /// Takes the last commit back. Its changes stay, and its message is given.
    pub fn undo(&self, expected: &str) -> R<String> {
        let now = self.status()?;
        if now.head.as_deref() != Some(expected) {
            return Err("The branch or its last commit changed. Review the latest commit and try again".into());
        }
        if now.branch.is_none() || now.under.is_some() {
            return Err("Switch to a branch and finish what git is doing before undoing a commit".into());
        }
        if self.pushed(&now)? {
            return Err("This commit is already on the remote branch, so undoing it would not take it back from others".into());
        }
        let message = self.message()?;
        let parents = self.run(&["rev-list", "--parents", "-n", "1", "HEAD"])?.split_whitespace().count().saturating_sub(1);
        match parents {
            0 => self.run(&["update-ref", "-d", "HEAD", expected]).and_then(|_| self.run(&["read-tree", "--empty"]))?,
            1 => self.run(&["reset", "-q", "--mixed", "HEAD~1"])?,
            _ => return Err("The last commit is a merge, which is not undone here".into()),
        };
        Ok(message)
    }
    /// A file as it was in a commit.
    pub fn at(&self, id: &str, path: &str) -> R<Option<Vec<u8>>> {
        let mut c = command(&self.top);
        c.args(["cat-file", "--filters", &format!("{id}:{path}")]);
        Ok(finish(c, None).ok())
    }
    /// Who made a commit, when and why, and which files it changed.
    pub fn about(&self, id: &str) -> R<String> {
        self.run(&["show", "--no-color", "--stat=100", "--format=%h by %an, %ad%n%n%B", "--date=format-local:%Y-%m-%d %H:%M", id])
    }
    /// What changed in a text since the last commit, as git shows it.
    pub fn diff(&self, item: &Item) -> R<String> {
        if !item.tracked {
            let bytes = fs::read(self.top.join(&item.path)).map_err(|e| format!("{}: {e}", item.path))?;
            return Ok(if bytes.contains(&0) { "A new file that is not text".into() } else { String::from_utf8_lossy(&bytes).lines().map(|l| format!("+{l}\n")).collect() });
        }
        self.run(&["diff", "--no-color", "--no-ext-diff", "HEAD", "--", &item.path])
    }
    /// The message of the last commit.
    pub fn message(&self) -> R<String> {
        Ok(self.run(&["log", "-1", "--format=%B"])?.trim_end().to_owned())
    }
    /// The last commits that changed the project, or one file of it.
    pub fn log(&self, path: Option<&str>, most: usize) -> R<Vec<Logged>> {
        if self.run(&["rev-parse", "-q", "--verify", "HEAD"]).is_err() {
            return Ok(vec![]);
        }
        let most = format!("-{most}");
        let out = self.run(&["log", &most, "--format=%H%x1f%s%x1f%an%x1f%at", "--", path.unwrap_or(self.place())])?;
        Ok(out.lines().filter_map(|l| {
            let mut p = l.split('\u{1f}');
            Some(Logged { id: p.next()?.to_owned(), summary: p.next()?.to_owned(), by: p.next()?.to_owned(), at: p.next()?.parse().ok()? })
        }).collect())
    }
    pub fn branches(&self) -> R<Vec<String>> {
        Ok(self.run(&["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/heads"])?.lines().map(str::to_owned).collect())
    }
    /// To a branch of this name, which is made here when there is none.
    pub fn switch(&self, name: &str) -> R<bool> {
        self.run(&["check-ref-format", "--branch", name]).map_err(|_| format!("'{name}' cannot be the name of a branch"))?;
        if self.branches()?.iter().any(|b| b == name) {
            return self.run(&["switch", "-q", name]).map(|_| false);
        }
        self.run(&["switch", "-q", "-c", name]).map(|_| true)
    }
    pub fn author(&self) -> R<Option<(String, String)>> {
        let of = |key| self.run(&["config", "--get", key]).ok().map(|v| v.trim().to_owned()).filter(|v| !v.is_empty());
        Ok(of("user.name").zip(of("user.email")))
    }
    /// For this repository alone.
    pub fn set_author(&self, name: &str, email: &str) -> R<()> {
        self.run(&["config", "user.name", name])?;
        self.run(&["config", "user.email", email]).map(drop)
    }
    /// Gives up the changes of a file. One that git never had is moved aside, to the folder that is given.
    pub fn discard(&self, item: &Item, stamp: i64) -> R<Option<PathBuf>> {
        let on_disk = self.top.join(&item.path);
        let kept = if on_disk.is_file() {
            // Also the changed version of one that git has: nobody else has that.
            let to = self.own()?.join("backplane-discarded").join(stamp.to_string()).join(&item.path);
            to.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| fs::copy(&on_disk, &to)).map_err(|e| format!("Could not keep a copy of '{}', so nothing was discarded: {e}", item.path))?;
            Some(to)
        } else {
            None
        };
        if !item.tracked {
            fs::remove_file(&on_disk).map_err(|e| format!("Could not discard '{}': {e}", item.path))?;
            let _ = self.run(&["rm", "-q", "--cached", "--ignore-unmatch", "--", &item.path]);
            return Ok(kept);
        }
        if let Some(from) = &item.from {
            self.run(&["restore", "--source=HEAD", "--staged", "--worktree", "--", from])?;
            self.run(&["rm", "-q", "-f", "--ignore-unmatch", "--", &item.path])?;
            let _ = fs::remove_file(&on_disk);
        } else if self.committed(&item.path)?.is_some() {
            self.run(&["restore", "--source=HEAD", "--staged", "--worktree", "--", &item.path])?;
        } else {
            self.run(&["rm", "-q", "-f", "--", &item.path])?;
        }
        Ok(kept)
    }
    /// One more line in the project's `.gitignore`: this file, or all that end like it.
    pub fn ignore(&self, item: &Item, all: bool) -> R<()> {
        let inside = item.path.strip_prefix(&self.inside).unwrap_or(&item.path).trim_start_matches('/');
        let line = if all {
            let ending = Path::new(inside).extension().ok_or("It has no ending")?.to_string_lossy().into_owned();
            format!("*.{}", escaped(&ending))
        } else {
            format!("/{}", escaped(inside))
        };
        let file = self.top.join(&self.inside).join(".gitignore");
        let mut text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        if text.lines().any(|l| l == line) {
            return Ok(());
        }
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(&line);
        text.push('\n');
        fs::write(&file, text).map_err(|e| format!("{}: {e}", file.display()))
    }

    fn talk(&self, args: &[&str], sign_in: Option<&SignIn>, stop: &Arc<AtomicBool>) -> Result<String, Refused> {
        let mut c = command(&self.top);
        if let Some(s) = sign_in {
            // First an empty one, which leaves out those that are set up and had nothing.
            c.args(["-c", "credential.helper=", "-c", "credential.helper=!f() { test \"$1\" = get && printf 'username=%s\\npassword=%s\\n' \"$BACKPLANE_GIT_NAME\" \"$BACKPLANE_GIT_WORD\"; }; f"]);
            c.env("BACKPLANE_GIT_NAME", &s.name).env("BACKPLANE_GIT_WORD", &s.password);
        }
        let mut child = c.args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(failed)?;
        let read = |from: Option<Box<dyn Read + Send>>| {
            std::thread::spawn(move || {
                let mut all = vec![];
                if let Some(mut from) = from {
                    let _ = from.read_to_end(&mut all);
                }
                all
            })
        };
        let out = read(child.stdout.take().map(|o| Box::new(o) as _));
        let err = read(child.stderr.take().map(|o| Box::new(o) as _));
        let ended = loop {
            if stop.load(Ordering::Relaxed) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(Refused::Cancelled);
            }
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(ended) => break ended,
                None => std::thread::sleep(Duration::from_millis(40)),
            }
        };
        let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        if ended.success() {
            return Ok(String::from_utf8_lossy(&out).into_owned());
        }
        let whole = String::from_utf8_lossy(&err);
        let has = |words: &[&str]| words.iter().any(|w| whole.contains(w));
        if has(&["could not read Username", "could not read Password", "Authentication failed", "terminal prompts disabled"]) {
            return Err(Refused::SignIn);
        }
        if has(&["[rejected]", "non-fast-forward", "fetch first"]) {
            return Err(Refused::Behind);
        }
        if has(&["Permission denied (publickey"]) {
            return Err(Refused::Other("The remote did not take your SSH key. Load it into your SSH agent, then try again".into()));
        }
        Err(Refused::Other(said(&err)))
    }
    /// Looks what the remote has.
    pub fn fetch(&self, sign_in: Option<&SignIn>, stop: &Arc<AtomicBool>) -> Result<(), Refused> {
        self.talk(&["fetch", "-q"], sign_in, stop).map(drop)
    }
    pub fn push(&self, sign_in: Option<&SignIn>, stop: &Arc<AtomicBool>) -> Result<(), Refused> {
        let s = self.status()?;
        let branch = s.branch.ok_or("This project is showing an old snapshot rather than a branch, so it cannot be pushed".to_owned())?;
        if !s.remote {
            return Err(Refused::Other("No remote is configured to push to.".into()));
        }
        if s.head.is_none() {
            return Err(Refused::Other("There are no commits to push.".into()));
        }
        if s.upstream.is_some() {
            return self.talk(&["push", "-q"], sign_in, stop).map(drop);
        }
        let remotes = self.run(&["remote"])?;
        let remote = remotes.lines().find(|r| *r == "origin").or(remotes.lines().next()).unwrap_or("origin");
        self.talk(&["push", "-q", "-u", remote, &branch], sign_in, stop).map(drop)
    }
    /// Gets what the remote has and merges it, or rebases when the repository is set to. A design file that both
    /// sides changed is not mixed line by line: that can be read and still be no design. It is a conflict.
    pub fn pull(&self, sign_in: Option<&SignIn>, stop: &Arc<AtomicBool>) -> Result<bool, Refused> {
        let s = self.status()?;
        if s.under.is_some() {
            return Err(Refused::Other("Finish or abandon what git is doing first".into()));
        }
        if s.branch.is_none() {
            return Err(Refused::Other("This project is showing an old snapshot rather than a branch, so there is nothing to merge into".into()));
        }
        self.fetch(sign_in, stop)?;
        let s = self.status()?;
        if s.upstream.is_none() {
            return Err(Refused::Other("This branch is not on the remote yet. Push it first".into()));
        }
        if s.behind == 0 {
            return Ok(false);
        }
        let rebase = self.run(&["config", "--get", "pull.rebase"]).is_ok_and(|v| !matches!(v.trim(), "false" | ""));
        let whole = tempfile::NamedTempFile::new().map_err(|e| e.to_string())?;
        fs::write(whole.path(), "*.kicad_* -merge\nfp-lib-table -merge\nsym-lib-table -merge\n").map_err(|e| e.to_string())?;
        let attributes = format!("core.attributesFile={}", whole.path().display());
        let args: &[&str] = if rebase { &["-c", &attributes, "rebase", "-q", "@{upstream}"] } else { &["-c", &attributes, "merge", "-q", "--no-edit", "@{upstream}"] };
        let done = self.talk(args, None, &Arc::new(AtomicBool::new(false)));
        match done {
            Ok(_) => Ok(true),
            Err(e) => {
                let all = self.conflicts()?;
                if !all.is_empty() {
                    return Err(Refused::Conflicts(all));
                }
                if let Refused::Other(why) = &e && (why.contains("would be overwritten") || why.contains("unstaged changes") || why.contains("uncommitted changes")) {
                    return Err(Refused::Other("There are changes that are not committed yet, and getting changes would overwrite them. Commit your changes first".into()));
                }
                Err(e)
            }
        }
    }
    pub fn conflicts(&self) -> R<Vec<String>> {
        Ok(self.run(&["diff", "--name-only", "--diff-filter=U", "-z"])?.split('\0').filter(|p| !p.is_empty()).map(str::to_owned).collect())
    }
    /// Settles a file that both sides changed. True when that was the last one and the merge is done.
    pub fn settle(&self, path: &str, theirs: bool) -> R<bool> {
        let under = self.status()?.under;
        // A rebase puts one's own commits on top of the others', so there the sides are the other way round.
        let side = if theirs != (under == Some(Under::Rebase)) { ("--theirs", "3") } else { ("--ours", "2") };
        if self.run(&["cat-file", "-e", &format!(":{}:{path}", side.1)]).is_ok() {
            self.run(&["checkout", side.0, "--", path])?;
            self.run(&["add", "--", path])?;
        } else {
            // That side has deleted it.
            self.run(&["rm", "-q", "-f", "--", path])?;
        }
        if !self.conflicts()?.is_empty() {
            return Ok(false);
        }
        match under {
            Some(Under::Rebase) => {
                self.run(&["rebase", "--continue"]).map(drop).or_else(|e| if self.conflicts().is_ok_and(|c| !c.is_empty()) { Ok(()) } else { Err(e) })?;
                Ok(self.conflicts()?.is_empty())
            }
            Some(Under::Merge) => self.run(&["commit", "-q", "--no-edit"]).map(|_| true),
            _ => Ok(true),
        }
    }
    pub fn abandon(&self, under: Under) -> R<()> {
        self.run(&[under.name(), "--abort"]).map(drop)
    }
}
/// A name in `.gitignore` that stands for itself.
fn escaped(name: &str) -> String {
    name.chars().flat_map(|c| matches!(c, '*' | '?' | '[' | '\\' | '#' | '!' | ' ').then_some('\\').into_iter().chain([c])).collect()
}

fn parse(out: &str) -> Status {
    let mut s = Status::default();
    let mut parts = out.split('\0');
    while let Some(line) = parts.next() {
        let mut add = |path: &str, from: Option<&str>, change, tracked| {
            if !passing(path) {
                s.items.push(Item { path: path.to_owned(), from: from.map(str::to_owned), change, tracked });
            }
        };
        let change = |xy: &str| match xy.as_bytes() {
            [_, b'D'] | [b'D', b'.'] => Change::Deleted,
            [b'A', _] | [_, b'A'] => Change::Added,
            _ => Change::Modified,
        };
        match line.split_once(' ') {
            Some(("#", rest)) => match rest.split_once(' ') {
                Some(("branch.oid", id)) if id != "(initial)" => s.head = Some(id.to_owned()),
                Some(("branch.head", name)) if name != "(detached)" => s.branch = Some(name.to_owned()),
                Some(("branch.upstream", name)) => s.upstream = Some(name.to_owned()),
                Some(("branch.ab", ab)) => {
                    let mut n = ab.split_whitespace().map(|n| n[1..].parse().unwrap_or(0));
                    (s.ahead, s.behind) = (n.next().unwrap_or(0), n.next().unwrap_or(0));
                }
                _ => {}
            },
            Some(("1", rest)) => {
                let f: Vec<&str> = rest.splitn(8, ' ').collect();
                if let [xy, .., path] = f[..] {
                    add(path, None, change(xy), true);
                }
            }
            Some(("2", rest)) => {
                let f: Vec<&str> = rest.splitn(9, ' ').collect();
                let from = parts.next();
                if let [_, .., path] = f[..] {
                    add(path, from, Change::Renamed, true);
                }
            }
            Some(("u", rest)) => {
                if let Some(path) = rest.splitn(10, ' ').nth(9) {
                    add(path, None, Change::Conflict, true);
                }
            }
            Some(("?", path)) => add(path, None, Change::Added, false),
            _ => {}
        }
    }
    s.items.sort_by(|a, b| a.path.cmp(&b.path));
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn put(repo: &Repo, name: &str, text: &str) {
        let path = repo.top.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    fn text(repo: &Repo, name: &str) -> Option<String> {
        fs::read_to_string(repo.top.join(name)).ok()
    }
    fn made(dir: &Path) -> Repo {
        let repo = Repo::make(dir).unwrap();
        repo.set_author("Test", "test@example.com").unwrap();
        // The machine's own settings are not what is tested.
        repo.run(&["config", "commit.gpgsign", "false"]).unwrap();
        repo.run(&["config", "core.hooksPath", "/dev/null"]).unwrap();
        repo.run(&["config", "core.autocrlf", "false"]).unwrap();
        repo
    }
    fn commit(repo: &Repo, only: &[&str], message: &str) {
        let s = repo.status().unwrap();
        let items: Vec<Item> = s.items.iter().filter(|i| only.is_empty() || only.contains(&i.path.as_str())).cloned().collect();
        repo.commit(&items, &Message { text: message.into(), amend: false }, s.head.as_deref()).unwrap();
    }
    fn shown(repo: &Repo) -> Vec<(String, Change)> {
        repo.status().unwrap().items.into_iter().map(|i| (i.path, i.change)).collect()
    }
    fn never() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    #[test]
    fn only_what_is_ticked_is_committed() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Repo::of(dir.path()), Ok(None));
        let repo = made(dir.path());
        for f in ["a.kicad_pcb", "b c [1].kicad_sch", "x.kicad_prl", "_autosave-a.kicad_pcb", ".history/HEAD", "-n.txt"] {
            put(&repo, f, "1");
        }
        assert_eq!(shown(&repo).iter().map(|i| i.0.as_str()).collect::<Vec<_>>(), ["-n.txt", ".gitignore", "a.kicad_pcb", "b c [1].kicad_sch"]);
        commit(&repo, &["b c [1].kicad_sch", "-n.txt"], "First\n\nMore about it");
        assert_eq!(shown(&repo).iter().map(|i| i.0.as_str()).collect::<Vec<_>>(), [".gitignore", "a.kicad_pcb"]);
        assert_eq!(repo.message().unwrap(), "First\n\nMore about it");
        commit(&repo, &[], "Rest");
        assert_eq!(shown(&repo), []);
        // What is prepared in the index by another git stays out of it.
        put(&repo, "a.kicad_pcb", "2");
        put(&repo, "-n.txt", "2");
        repo.run(&["add", "--", "-n.txt"]).unwrap();
        fs::remove_file(repo.top.join("b c [1].kicad_sch")).unwrap();
        commit(&repo, &["a.kicad_pcb", "b c [1].kicad_sch"], "Two");
        assert_eq!(shown(&repo), [("-n.txt".into(), Change::Modified)]);
        assert_eq!(repo.committed("b c [1].kicad_sch"), Ok(None));
        assert_eq!(repo.committed("a.kicad_pcb"), Ok(Some(b"2".to_vec())));
        assert_eq!(repo.log(Some("a.kicad_pcb"), 9).unwrap().iter().map(|l| l.summary.as_str()).collect::<Vec<_>>(), ["Two", "Rest"]);
        let s = repo.status().unwrap();
        let none = |text: &str| repo.commit(&[], &Message { text: text.into(), amend: false }, s.head.as_deref()).unwrap_err();
        assert_eq!((none(" "), none("x")), ("Write a summary to commit.".into(), "Tick a file to commit it.".into()));
        assert!(repo.commit(&s.items, &Message { text: "x".into(), amend: false }, Some("gone")).unwrap_err().contains("changed while preparing"));
    }
    #[test]
    fn a_commit_is_amended_and_undone_until_it_is_pushed() {
        let (dir, far) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let repo = made(dir.path());
        put(&repo, "a.kicad_pcb", "1");
        commit(&repo, &[], "One");
        let head = || repo.status().unwrap().head.unwrap();
        repo.commit(&[], &Message { text: "First".into(), amend: true }, Some(&head())).unwrap();
        assert_eq!(repo.log(None, 9).unwrap().iter().map(|l| l.summary.as_str()).collect::<Vec<_>>(), ["First"]);
        put(&repo, "a.kicad_pcb", "2");
        commit(&repo, &[], "Second");
        assert_eq!(repo.undo(&head()).unwrap(), "Second");
        assert_eq!((shown(&repo), text(&repo, "a.kicad_pcb").as_deref()), (vec![("a.kicad_pcb".into(), Change::Modified)], Some("2")));
        // Also the very first one.
        assert_eq!(repo.undo(&head()).unwrap(), "First");
        assert_eq!(repo.status().unwrap().head, None);
        assert_eq!(shown(&repo).len(), 2);
        commit(&repo, &[], "Again");
        assert_eq!(repo.push(None, &never()), Err(Refused::Other("No remote is configured to push to.".into())));
        finish({ let mut c = command(far.path()); c.args(["init", "-q", "--bare"]); c }, None).unwrap();
        repo.run(&["remote", "add", "origin", &far.path().to_string_lossy()]).unwrap();
        repo.push(None, &never()).unwrap();
        let s = repo.status().unwrap();
        assert_eq!((s.ahead, s.behind, s.upstream.is_some()), (0, 0, true));
        assert!(repo.undo(&head()).unwrap_err().contains("already on the remote"));
        assert_eq!(repo.commit(&[], &Message { text: "x".into(), amend: true }, Some(&head())), Err("Only an unpushed commit can be amended.".into()));
    }
    #[test]
    fn both_sides_changing_a_design_is_settled_by_the_person() {
        let (one, two, far) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        finish({ let mut c = command(far.path()); c.args(["init", "-q", "--bare"]); c }, None).unwrap();
        let far = far.path().to_string_lossy().into_owned();
        let a = made(one.path());
        // Changes this far apart are mixed by git without a word.
        let board = |top: &str, end: &str| format!("(kicad_pcb {top}\n{}{end})\n", "(x)\n".repeat(40));
        put(&a, "p/a.kicad_pcb", &board("1", "1"));
        put(&a, "p/gone.kicad_sch", "1");
        put(&a, "notes.md", &board("1", "1"));
        commit(&a, &[], "Start");
        a.run(&["remote", "add", "origin", &far]).unwrap();
        a.push(None, &never()).unwrap();
        finish({ let mut c = command(two.path()); c.args(["clone", "-q", &far, "."]); c }, None).unwrap();
        for rebase in [false, true] {
            let b = made(two.path());
            b.run(&["config", "pull.rebase", if rebase { "true" } else { "false" }]).unwrap();
            let n = u8::from(rebase);
            assert_eq!(b.pull(None, &never()), Ok(false), "nothing new");
            put(&a, "p/a.kicad_pcb", &board(&format!("theirs{n}"), "1"));
            put(&a, "notes.md", &board(&format!("theirs{n}"), if n == 0 { "1" } else { "mine0" }));
            commit(&a, &[], "Theirs");
            a.push(None, &never()).unwrap();
            put(&b, "p/a.kicad_pcb", &board("1", &format!("mine{n}")));
            put(&b, "notes.md", &board(if n == 0 { "1" } else { "theirs0" }, &format!("mine{n}")));
            commit(&b, &[], "Mine");
            assert_eq!(b.push(None, &never()), Err(Refused::Behind));
            assert_eq!(b.pull(None, &never()), Err(Refused::Conflicts(vec!["p/a.kicad_pcb".into()])), "rebase {rebase}");
            assert_eq!(b.status().unwrap().under, Some(if rebase { Under::Rebase } else { Under::Merge }));
            assert!(text(&b, "notes.md").unwrap().contains(&format!("mine{n}")) && text(&b, "notes.md").unwrap().contains(&format!("theirs{n}")), "text is merged");
            // Given up it is as before, and then settled for real.
            b.abandon(b.status().unwrap().under.unwrap()).unwrap();
            assert_eq!(text(&b, "p/a.kicad_pcb").unwrap(), board("1", &format!("mine{n}")));
            assert!(matches!(b.pull(None, &never()), Err(Refused::Conflicts(_))));
            assert_eq!(b.settle("p/a.kicad_pcb", !rebase), Ok(true));
            let want = if rebase { board("1", "mine1") } else { board("theirs0", "1") };
            assert_eq!(text(&b, "p/a.kicad_pcb").unwrap(), want, "rebase {rebase}");
            assert_eq!((b.status().unwrap().under, shown(&b).len()), (None, 0));
            b.push(None, &never()).unwrap();
            a.pull(None, &never()).unwrap();
        }
    }
    #[test]
    fn a_merge_takes_in_nothing_that_was_not_ticked() {
        let tmp = tempfile::tempdir().unwrap();
        let whole = made(tmp.path());
        put(&whole, "board/a.kicad_pcb", "a");
        put(&whole, "board/notes.txt", "one");
        put(&whole, "firmware/main.c", "one");
        whole.run(&["add", "-A"]).unwrap();
        whole.run(&["commit", "-qm", "first"]).unwrap();
        whole.run(&["checkout", "-qb", "other"]).unwrap();
        put(&whole, "firmware/main.c", "theirs");
        put(&whole, "board/b.kicad_pcb", "b");
        whole.run(&["add", "-A"]).unwrap();
        whole.run(&["commit", "-qm", "theirs"]).unwrap();
        whole.run(&["checkout", "-q", "-"]).unwrap();
        put(&whole, "firmware/main.c", "mine");
        whole.run(&["commit", "-qam", "mine"]).unwrap();
        assert!(whole.run(&["merge", "-q", "other"]).is_err());

        let repo = Repo::of(&whole.top.join("board")).unwrap().unwrap();
        put(&whole, "secret.env", "outside the project");
        put(&whole, "board/key.pem", "not ticked");
        put(&whole, "board/notes.txt", "not ticked either");
        put(&whole, "board/c.kicad_pcb", "ticked");
        let ticked = |repo: &Repo| repo.status().unwrap().items.into_iter().filter(|i| i.path == "board/c.kicad_pcb").collect::<Vec<_>>();
        let message = Message { text: "Both".into(), amend: false };
        let go = |repo: &Repo| repo.commit(&ticked(repo), &message, repo.status().unwrap().head.as_deref());
        // The panel does not list this one, so it has to be named.
        assert_eq!(go(&repo).unwrap_err(), "Resolve the conflicts first: firmware/main.c");
        put(&whole, "firmware/main.c", "both");
        whole.run(&["add", "firmware/main.c"]).unwrap();
        go(&repo).unwrap();
        let has: Vec<String> = whole.run(&["ls-tree", "-r", "--name-only", "HEAD"]).unwrap().lines().map(str::to_owned).collect();
        assert_eq!(has, [".gitignore", "board/a.kicad_pcb", "board/b.kicad_pcb", "board/c.kicad_pcb", "board/notes.txt", "firmware/main.c"]);
        assert_eq!(whole.run(&["show", "HEAD:board/notes.txt"]).unwrap(), "one");
        assert_eq!(whole.run(&["rev-list", "--parents", "-n1", "HEAD"]).unwrap().split_whitespace().count(), 3, "it is a merge");
        assert_eq!(whole.run(&["status", "--porcelain"]).unwrap().lines().count(), 3);
    }
    #[test]
    fn what_is_discarded_is_kept_aside_and_ignored_files_go() {
        let dir = tempfile::tempdir().unwrap();
        let repo = made(dir.path());
        put(&repo, "p/a.kicad_pcb", "1");
        commit(&repo, &[], "One");
        put(&repo, "p/a.kicad_pcb", "2");
        put(&repo, "p/new #1.txt", "n");
        let s = repo.status().unwrap();
        for item in &s.items {
            let kept = repo.discard(item, 7).unwrap().unwrap();
            assert_eq!(fs::read_to_string(kept).unwrap(), if item.tracked { "2" } else { "n" });
        }
        assert_eq!((shown(&repo), text(&repo, "p/a.kicad_pcb").as_deref(), text(&repo, "p/new #1.txt")), (vec![], Some("1"), None));
        // In a project below the top the line is about that folder.
        let below = Repo::of(&dir.path().join("p")).unwrap().unwrap();
        assert_eq!(below.inside, "p");
        put(&below, "p/new #1.txt", "n");
        put(&below, "p/b.log", "n");
        put(&below, "other.txt", "not of this project");
        let items = below.status().unwrap().items;
        assert_eq!(items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), ["p/b.log", "p/new #1.txt"]);
        below.ignore(&items[0], true).unwrap();
        below.ignore(&items[1], false).unwrap();
        assert_eq!(text(&below, "p/.gitignore").unwrap(), "*.log\n/new\\ \\#1.txt\n");
        assert_eq!(shown(&below), [("p/.gitignore".into(), Change::Added)]);
    }
    #[test]
    fn branches_are_made_and_switched_to() {
        let dir = tempfile::tempdir().unwrap();
        let repo = made(dir.path());
        put(&repo, "a", "1");
        commit(&repo, &[], "One");
        let first = repo.status().unwrap().branch.unwrap();
        assert_eq!(repo.switch("try/this"), Ok(true));
        assert_eq!(repo.status().unwrap().branch.as_deref(), Some("try/this"));
        assert_eq!(repo.switch(&first), Ok(false));
        assert!(repo.switch("no good..name").unwrap_err().contains("cannot be the name"));
        assert_eq!(repo.author(), Ok(Some(("Test".into(), "test@example.com".into()))));
    }
    #[test]
    fn a_request_can_be_stopped_and_shows_no_password() {
        let dir = tempfile::tempdir().unwrap();
        let repo = made(dir.path());
        assert_eq!(repo.fetch(None, &Arc::new(AtomicBool::new(true))), Err(Refused::Cancelled));
        assert_eq!(format!("{:?}", SignIn { name: "me".into(), password: "word".into() }), "SignIn(…)");
    }
}
