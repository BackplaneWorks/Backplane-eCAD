//! KiCad API clients on the documents that are open here: an agent's edit is in the person's
//! document at once, and the other way round. `crate::nng` moves the bytes.
//!
//! The person's calls and the agents' requests take turns. One turn covers everything a click
//! needs, so no agent can commit between looking an item up and changing it. The person goes
//! first whenever both are waiting.
//!
//! A document is attached at the first request, on the caller's thread: attaching parses the file,
//! which would double the time a large board takes to open.
use super::blood::{Api, library, read, status};
use super::{Stamp, mm};
use crate::canvas::Rect;
use kicad_blood_sys::*;
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, MutexGuard},
    thread::ThreadId,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Turns {
    owner: Option<ThreadId>,
    depth: usize,
    /// People's threads that wait for theirs.
    people: Vec<ThreadId>,
}
static TURNS: Mutex<Turns> = Mutex::new(Turns { owner: None, depth: 0, people: Vec::new() });
static NEXT: Condvar = Condvar::new();

/// The documents are this thread's until it is dropped. A thread may take it again.
pub struct Turn(());
impl Drop for Turn {
    fn drop(&mut self) {
        let mut t = lock(&TURNS);
        t.depth -= 1;
        if t.depth == 0 {
            t.owner = None;
            NEXT.notify_all();
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn take(person: bool) -> Turn {
    let me = std::thread::current().id();
    let mut t = lock(&TURNS);
    if t.owner != Some(me) {
        if person {
            t.people.push(me);
        }
        while t.owner.is_some() || (!person && !t.people.is_empty()) {
            t = NEXT.wait(t).unwrap_or_else(|e| e.into_inner());
        }
        t.people.retain(|p| *p != me);
        t.owner = Some(me);
    }
    t.depth += 1;
    Turn(())
}
pub(super) fn person() -> Turn {
    take(true)
}
/// A turn that lets the person go first.
pub(super) fn background() -> Turn {
    take(false)
}
/// The turn if no one has it, for work that can wait a frame.
pub(super) fn person_now() -> Option<Turn> {
    let me = std::thread::current().id();
    let mut t = lock(&TURNS);
    if t.owner.is_some_and(|o| o != me) {
        return None;
    }
    t.owner = Some(me);
    t.depth += 1;
    Some(Turn(()))
}

/// A claim an agent holds, or the person.
#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    pub token: u64,
    pub actor: String,
    pub human: bool,
    pub uuids: Vec<String>,
    pub areas: Vec<Rect>,
    pub expires: Instant,
}

enum State {
    Waiting,
    Attached,
    /// The file is not what was read or saved here, so a save by an agent would undo that change.
    Changed,
}

struct Entry {
    doc: u64,
    path: PathBuf,
    /// The file as it was read or saved here, and whether that is still to be compared.
    stamp: Option<Stamp>,
    compare: bool,
    state: State,
    /// While waiting: the engine has said that no agent changed this sheet before it was opened here. Whatever
    /// an agent does from then on attaches the document first.
    clear: bool,
    /// It took over what agents had changed before it was opened here, so its first revision is not the file.
    handed: bool,
    claims: Vec<Claim>,
    merges: Vec<MergeNotice>,
    pending_review: Option<Value>,
}

struct OpenCommit {
    id: String,
    doc_type: u64,
    filename: String,
    project_path: String,
    /// Attached document handles that owned this commit at `BeginCommit` time.
    /// Used on confirmed `kb_ipc_detach` so detaching an unrelated sibling or child
    /// never clears a still-attached root's commit.
    docs: Vec<u64>,
}

struct Desk {
    server: u64,
    /// The client name that means the person. No one else can know it.
    person: String,
    docs: Vec<Entry>,
    closed: Vec<u64>,
    open_commits: Vec<OpenCommit>,
}
static DESK: Mutex<Desk> = Mutex::new(Desk {
    server: 0,
    person: String::new(),
    docs: Vec::new(),
    closed: Vec::new(),
    open_commits: Vec::new(),
});

/// One attached document reported by the engine's `ListDocuments`.
#[derive(Clone, Debug)]
pub(crate) struct EngineDoc {
    pub path: PathBuf,
    pub kind: String,
    pub seq: u64,
    pub modified: bool,
    pub open_commits: u64,
    /// Length and time of the file as the engine read or wrote it. Older ones do not tell.
    pub file: Option<(u64, i64)>,
}

/// Snapshot of engine documents under the caller's turn.
/// `has_open_commits` is `false` ONLY when `server == 0` or a successful `ListDocuments` reply
/// came from an older `libkicad_blood` omitting `open_commits` — `docs` is still preserved for
/// `modified` checks even on older libraries.
#[derive(Clone, Debug)]
pub(crate) struct EngineDocs {
    docs: Vec<EngineDoc>,
    has_open_commits: bool,
}

impl EngineDocs {
    pub(crate) fn has_any_open_commit(&self) -> bool {
        if self.has_open_commits {
            self.docs.iter().any(|d| d.open_commits > 0)
        } else {
            !lock(&DESK).open_commits.is_empty()
        }
    }
    pub(crate) fn has_open_commit(&self, path: &Path) -> bool {
        if self.has_open_commits {
            let canon = canonical_path(path).unwrap_or_else(|_| path.to_path_buf());
            self.docs.iter().any(|d| {
                d.open_commits > 0
                    && canonical_path(&d.path).unwrap_or_else(|_| d.path.clone()) == canon
            })
        } else {
            lock(&DESK)
                .open_commits
                .iter()
                .any(|c| commit_matches_path(c, path))
        }
    }
    /// Whether the engine has this file open, under whatever name.
    pub(crate) fn has(&self, path: &Path) -> bool {
        let real = canonical_path(path).ok();
        self.docs.iter().any(|d| exact_doc_key(&d.path) == exact_doc_key(path) || real.is_some() && canonical_path(&d.path).ok() == real)
    }
    pub(crate) fn modified_docs(&self) -> &[EngineDoc] {
        &self.docs
    }
}

/// Take ONE `ListDocuments` snapshot under the caller's turn.
/// Returns `Err` if `prepare(a, true)` cannot flush pending detaches or `dispatch` is busy
/// (e.g. a `Run*` preview holds the server) — never silently falling back to the Rust tracker.
pub(crate) fn snapshot_engine_docs() -> Result<EngineDocs, String> {
    let _turn = person();
    let server = lock(&DESK).server;
    if server == 0 {
        return Ok(EngineDocs { docs: Vec::new(), has_open_commits: false });
    }
    let a = library()?;
    if !prepare(a, true)? {
        return Err("engine is busy".into());
    }
    let reply = match dispatch(
        a,
        server,
        &call("", "kiapi.backplane.v2.ListDocuments", &[]),
        Duration::ZERO,
    )? {
        Some(Answer::Reply(bytes)) => bytes,
        _ => return Err("engine is busy".into()),
    };
    let Some(json_bytes) = part(&reply, 3)
        .and_then(|any| part(any, 2))
        .and_then(|body| part(body, 1))
    else {
        return Err("engine returned malformed ListDocuments".into());
    };
    let val: Value = serde_json::from_slice(json_bytes).map_err(|e| e.to_string())?;
    parse_engine_docs(&val)
}

fn parse_engine_docs(val: &Value) -> Result<EngineDocs, String> {
    let Some(raw_docs) = val["documents"].as_array() else {
        return Err("engine returned malformed ListDocuments".into());
    };
    let some_commits = raw_docs.iter().any(|d| d.get("open_commits").is_some());
    let all_commits = raw_docs.iter().all(|d| d.get("open_commits").is_some());
    if some_commits && !all_commits {
        return Err("engine returned ListDocuments with mixed open_commits presence".into());
    }
    let has_open_commits = raw_docs.is_empty() || all_commits;
    let docs = raw_docs
        .iter()
        .map(|d| {
            let path = d
                .get("doc_id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "engine returned ListDocuments row without doc_id".to_owned())?;
            let kind = d
                .get("kind")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "engine returned ListDocuments row without kind".to_owned())?;
            let modified = d
                .get("modified")
                .and_then(Value::as_bool)
                .ok_or_else(|| "engine returned ListDocuments row without modified".to_owned())?;
            let open_commits = match d.get("open_commits") {
                None => 0,
                Some(v) => v
                    .as_u64()
                    .ok_or_else(|| "engine returned ListDocuments row with invalid open_commits".to_owned())?,
            };
            let file = match (d.get("file_len"), d.get("file_ns")) {
                (None, None) => None,
                (Some(l), Some(n)) => Some((
                    l.as_u64()
                        .ok_or_else(|| "engine returned ListDocuments row with invalid file_len".to_owned())?,
                    n.as_i64()
                        .ok_or_else(|| "engine returned ListDocuments row with invalid file_ns".to_owned())?,
                )),
                _ => {
                    return Err("engine returned ListDocuments row with partial file stamp".into());
                }
            };
            Ok(EngineDoc {
                path: PathBuf::from(path),
                kind: kind.to_owned(),
                seq: d.get("seq").and_then(Value::as_u64).unwrap_or(0),
                modified,
                open_commits,
                file,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(EngineDocs { docs, has_open_commits })
}

fn schematic_root_spec(root: &Path) -> Option<Vec<u8>> {
    let canon = canonical_path(root).unwrap_or_else(|_| root.to_path_buf());
    let s = canon.to_str()?;
    // `type = DOCTYPE_SCHEMATIC (1)`, absolute root `doc_id` in field 4, no `sheet_path` (field 3)
    // so Blood resolves that exact root and walks its true hierarchy (`sch_sheets.blood:385-419`).
    Some([vec![8, 1], field(4, s.as_bytes())].concat())
}

/// True if `root` or any lazy-opened descendant in its hierarchy is modified in the engine.
/// Usable under the caller's turn from `Close`, window close, tab close, or `unsaved_here`.
pub(crate) fn schematic_root_modified(root: &Path) -> Result<bool, String> {
    let _turn = person();
    let server = lock(&DESK).server;
    if server == 0 {
        return Ok(false);
    }
    let Some(spec) = schematic_root_spec(root) else {
        return Ok(false);
    };
    let a = library()?;
    let req = call("", "kiapi.common.commands.GetDocumentModifiedState", &field(1, &spec));
    match dispatch(a, server, &req, Duration::ZERO)? {
        Some(Answer::Reply(bytes)) if part(&bytes, 2).is_some_and(|s| number(s, 1) == 1) => {
            let state = part(&bytes, 3)
                .and_then(|any| part(any, 2))
                .map(|body| number(body, 1))
                .unwrap_or(0);
            Ok(state == 2)
        }
        // Not attached in the engine (e.g. never served to agents): no engine-only edits.
        Some(Answer::Reply(_)) => Ok(false),
        _ => Err("engine is busy".into()),
    }
}

/// Save `root` and all dirty lazy-opened descendants in its hierarchy via `SaveDocument`
/// (`sch_sheets.blood::save_schematic_target`), checking external stamps first.
pub(crate) fn save_schematic_root(root: &Path) -> Result<(), String> {
    let _turn = person();
    let server = lock(&DESK).server;
    if server == 0 {
        return Ok(());
    }
    let Some(spec) = schematic_root_spec(root) else {
        return Ok(());
    };
    let a = library()?;
    let req = call("", "kiapi.common.commands.SaveDocument", &field(1, &spec));
    match dispatch(a, server, &req, Duration::ZERO)? {
        Some(Answer::Reply(bytes)) if part(&bytes, 2).is_some_and(|s| number(s, 1) == 1) => {
            remember_api_saves(a);
            Ok(())
        }
        Some(Answer::Reply(bytes)) => {
            let msg = part(&bytes, 2)
                .and_then(|s| part(s, 2))
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or("SaveDocument failed");
            Err(msg.to_owned())
        }
        _ => Err("engine is busy".into()),
    }
}

/// Explicitly discard server-owned lazy child sheets owned by `root_path` (called only when the
/// user chooses Discard or `Close(CM_DISCARD)`). Returns `Err` if the engine is busy or the loaded
/// `libkicad_blood` predates `kb_ipc_discard_lazy`.
pub(crate) fn discard_lazy_children(root_path: &Path) -> Result<(), String> {
    let server = lock(&DESK).server;
    if server == 0 {
        return Ok(());
    }
    let canon = canonical_path(root_path).unwrap_or_else(|_| root_path.to_path_buf());
    let Some(name) = canon.to_str() else {
        return Ok(());
    };
    let a = library()?;
    let Some(code) = (unsafe { a.ipc_discard_lazy(server, name.as_ptr(), name.len()) }) else {
        return Err("engine does not support kb_ipc_discard_lazy".into());
    };
    status("discard lazy children", code)?;
    ring();
    Ok(())
}

/// Explicitly discard one server-owned lazy sheet (`sheet_path`) on behalf of `root_path`
/// (never touches host-attached docs, foreign roots' sheets, or shared sheets owned by another
/// currently host-attached root). `sheet_path` is passed verbatim (exact `ListDocuments` `doc_id`,
/// NOT canonicalized) so symlink aliases match the engine's logical `doc_id`.
pub(crate) fn discard_lazy_sheet(root_path: &Path, sheet_path: &Path) -> Result<(), String> {
    let server = lock(&DESK).server;
    if server == 0 {
        return Ok(());
    }
    let root_canon = if root_path.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        canonical_path(root_path).unwrap_or_else(|_| root_path.to_path_buf())
    };
    let (Some(r), Some(s)) = (root_canon.to_str(), sheet_path.to_str()) else {
        return Ok(());
    };
    let a = library()?;
    let Some(code) = (unsafe { a.ipc_discard_sheet(server, r.as_ptr(), r.len(), s.as_ptr(), s.len()) }) else {
        return Err("engine does not support kb_ipc_discard_sheet".into());
    };
    status("discard lazy sheet", code)?;
    ring();
    Ok(())
}

/// The body of the engine's answer to a request about one document or none.
fn asked(kind: &str, body: &[u8]) -> Result<Vec<u8>, String> {
    // Between the calls of agents, not into one. This thread may have the turn already.
    let _turn = person();
    let server = lock(&DESK).server;
    match dispatch(library()?, server, &call("", kind, body), Duration::ZERO)? {
        Some(Answer::Reply(bytes)) => message(&bytes),
        _ => Err("engine is busy".into()),
    }
}
/// Whether the engine knows `only_this_sheet`. An older one ignores it and saves the sheets below too.
pub(crate) fn saves_one_sheet() -> Result<bool, String> {
    Ok(texts(&asked("kiapi.backplane.GetCapabilities", &[])?, 5).iter().any(|c| c == "save-one-sheet"))
}
/// A schematic sheet as the engine has it, with what is unsaved.
pub(crate) fn engine_text(path: &Path) -> Result<String, String> {
    let name = path.to_str().ok_or("The path is not text")?;
    let spec = [vec![8, 1], field(4, name.as_bytes())].concat();
    let reply = asked("kiapi.common.commands.SaveDocumentToString", &field(1, &spec))?;
    texts(&reply, 2).pop().ok_or_else(|| format!("The engine gave no text for {}", path.display()))
}

fn check_unique_schematic_basename<'a>(
    docs: &[EngineDoc],
    target_key: &str,
    basename: &'a str,
) -> Result<&'a str, String> {
    let matches: Vec<&EngineDoc> = docs
        .iter()
        .filter(|d| {
            d.kind == "sch"
                && d.path.file_name().and_then(|s| s.to_str()) == Some(basename)
        })
        .collect();
    if matches.len() == 1 {
        let only = &matches[0].path;
        let only_key = exact_doc_key(&canonical_path(only).unwrap_or_else(|_| only.clone()));
        if only_key == target_key {
            return Ok(basename);
        }
    }
    Err(format!(
        "Cannot safely query active variant for {basename}: ambiguous or unopened schematic root"
    ))
}

fn query_current_variant(key: &str, doc_type: u8) -> Result<Option<String>, String> {
    let full_spec = [vec![8, doc_type], field(4, key.as_bytes())].concat();
    match asked("kiapi.common.commands.GetCurrentVariant", &field(1, &full_spec)) {
        Ok(reply) => Ok(texts(&reply, 1).into_iter().find(|s| !s.is_empty())),
        Err(err) if doc_type == 1 && err.contains("no handler available for request of type doc") => {
            let basename = Path::new(key)
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| err.clone())?;
            let snap = snapshot_engine_docs()?;
            let safe = check_unique_schematic_basename(&snap.docs, key, basename)?;
            let base_spec = [vec![8, 1], field(4, safe.as_bytes())].concat();
            let reply = asked("kiapi.common.commands.GetCurrentVariant", &field(1, &base_spec))?;
            Ok(texts(&reply, 1).into_iter().find(|s| !s.is_empty()))
        }
        Err(err) => Err(err),
    }
}

/// Active variant name from the engine (`kiapi.common.commands.GetCurrentVariant`) under the
/// caller's turn (`doc_type`: `1` = schematic, `3` = board). Uses the exact attached full path in
/// `DocumentSpecifier` field 4; for `DOC_SCH` on older engines that only match by basename, checks
/// `snapshot_engine_docs()` and refuses unless exactly one open schematic has that basename and it
/// is the intended root. Propagates busy or error replies rather than silently falling back to base.
pub(crate) fn current_variant(doc: u64, doc_type: u8) -> Result<Option<String>, String> {
    if lock(&DESK).server == 0 {
        return Ok(None);
    }
    let Some(key) = attached_only_doc_key(doc) else {
        return Ok(None);
    };
    query_current_variant(&key, doc_type)
}

/// Active variant name for a specific document file path (e.g. the owning schematic root when
/// editing a shared child sheet, since `GetCurrentVariant` stores the variant per root document).
pub(crate) fn current_variant_for_path(path: &Path, doc_type: u8) -> Result<Option<String>, String> {
    if lock(&DESK).server == 0 {
        return Ok(None);
    }
    let c = canonical_path(path).unwrap_or_else(|_| path.to_path_buf());
    let key = exact_doc_key(&c);
    query_current_variant(&key, doc_type)
}

fn send_set_current_variant(key: &str, doc_type: u8, name: Option<&str>) -> Result<(), String> {
    let build = |spec_key: &str| {
        let spec = [vec![8, doc_type], field(4, spec_key.as_bytes())].concat();
        let mut req = field(1, &spec);
        if let Some(n) = name.filter(|s| !s.is_empty()) {
            req.extend(field(2, n.as_bytes()));
        }
        req
    };
    match asked("kiapi.common.commands.SetCurrentVariant", &build(key)) {
        Ok(_) => Ok(()),
        Err(err) if doc_type == 1 && err.contains("no handler available for request of type doc") => {
            let basename = Path::new(key)
                .file_name()
                .and_then(|s| s.to_str())
                .ok_or_else(|| err.clone())?;
            let snap = snapshot_engine_docs()?;
            let safe = check_unique_schematic_basename(&snap.docs, key, basename)?;
            asked("kiapi.common.commands.SetCurrentVariant", &build(&safe))?;
            Ok(())
        }
        Err(err) => Err(err),
    }
}

/// Set (or clear to default when `None`) the active variant on the engine
/// (`kiapi.common.commands.SetCurrentVariant`) for a specific document file path.
pub(crate) fn set_current_variant_for_path(
    path: &Path,
    doc_type: u8,
    name: Option<&str>,
) -> Result<(), String> {
    if lock(&DESK).server == 0 {
        return Ok(());
    }
    let c = canonical_path(path).unwrap_or_else(|_| path.to_path_buf());
    let key = exact_doc_key(&c);
    send_set_current_variant(&key, doc_type, name)
}

/// Save an engine-only modified document under the caller's turn using its exact `ListDocuments`
/// `doc_id` (NOT canonicalized) so a dirty symlink alias saves itself rather than a clean real path.
/// Sheets below a schematic sheet keep their changes unsaved; an engine without `save-one-sheet` still writes them too.
pub(crate) fn save_engine_document(path: &Path, kind_word: &str) -> Result<(), String> {
    let _turn = person();
    let server = lock(&DESK).server;
    if server == 0 {
        return Ok(());
    }
    let Some(s) = path.to_str() else {
        return Ok(());
    };
    let a = library()?;
    let doc_type = if kind_word == "sch" { 1u8 } else { 3u8 };
    let spec = [vec![8, doc_type], field(4, s.as_bytes())].concat();
    let mut body = field(1, &spec);
    if kind_word == "sch" {
        // `only_this_sheet`
        varint(100 << 3, &mut body);
        varint(1, &mut body);
    }
    let req = call("", "kiapi.common.commands.SaveDocument", &body);
    match dispatch(a, server, &req, Duration::ZERO)? {
        Some(Answer::Reply(bytes)) if part(&bytes, 2).is_some_and(|s| number(s, 1) == 1) => {
            remember_api_saves(a);
            ring();
            Ok(())
        }
        Some(Answer::Reply(bytes)) => {
            let msg = part(&bytes, 2)
                .and_then(|s| part(s, 2))
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or("SaveDocument failed");
            Err(msg.to_owned())
        }
        _ => Err("engine is busy".into()),
    }
}

/// True when any agent holds an open `BeginCommit` on the engine.
#[cfg(test)]
pub(crate) fn has_any_open_commit() -> bool {
    snapshot_engine_docs().map_or(true, |d| d.has_any_open_commit())
}

fn commit_direct_match(c: &OpenCommit, path: &Path) -> bool {
    // KiCad `DocumentType`: DOCTYPE_SCHEMATIC = 1, DOCTYPE_PCB = 3.
    let want = match path.extension().and_then(|e| e.to_str()) {
        Some("kicad_pcb") => 3,
        Some("kicad_sch") => 1,
        _ => return false,
    };
    if c.doc_type != 0 && c.doc_type != want {
        return false;
    }
    let canon = canonical_path(path).unwrap_or_else(|_| path.to_path_buf());
    if c.filename.is_empty() {
        return if !c.project_path.is_empty() {
            let dir = canonical_path(Path::new(&c.project_path))
                .unwrap_or_else(|_| PathBuf::from(&c.project_path));
            canon.starts_with(&dir)
        } else {
            true
        };
    }
    let p = Path::new(&c.filename);
    if p.is_absolute() {
        canonical_path(p).unwrap_or_else(|_| p.to_path_buf()) == canon
    } else if !c.project_path.is_empty() {
        let full = Path::new(&c.project_path).join(p);
        canonical_path(&full).unwrap_or(full) == canon
    } else {
        canon.file_name() == p.file_name()
    }
}

fn commit_matches_path(c: &OpenCommit, path: &Path) -> bool {
    if commit_direct_match(c, path) {
        return true;
    }
    // Schematic commits span their hierarchy, so closing any sheet in the same project
    // directory is also blocked while the root commit is open.
    if path.extension().and_then(|e| e.to_str()) == Some("kicad_sch") && (c.doc_type == 0 || c.doc_type == 1) {
        let canon = canonical_path(path).unwrap_or_else(|_| path.to_path_buf());
        let dir = if !c.project_path.is_empty() {
            Some(PathBuf::from(&c.project_path))
        } else {
            Path::new(&c.filename)
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .map(Path::to_path_buf)
        };
        if let Some(d) = dir {
            let cd = canonical_path(&d).unwrap_or(d);
            return canon.starts_with(&cd);
        }
    }
    false
}

fn clear_detached_commit(desk: &mut Desk, doc: u64) {
    desk.open_commits.retain_mut(|c| {
        if c.docs.is_empty() {
            return true;
        }
        c.docs.retain(|d| *d != doc);
        !c.docs.is_empty()
    });
}

/// True when any agent holds an open `BeginCommit` covering `path` (including schematic hierarchies).
#[cfg(test)]
pub(crate) fn has_open_commit(path: &Path) -> bool {
    snapshot_engine_docs().map_or(true, |d| d.has_open_commit(path))
}

fn record_commit_lifecycle(request: &[u8], reply: &[u8]) {
    let status = part(reply, 2).map(|s| number(s, 1)).unwrap_or(0);
    match kind(request) {
        Some("kiapi.common.commands.BeginCommit") if status == 1 => {
            let Some(id) = part(reply, 3)
                .and_then(|any| part(any, 2))
                .and_then(|body| part(body, 1))
                .and_then(|cid| part(cid, 1))
                .and_then(|b| std::str::from_utf8(b).ok())
                .filter(|s| !s.is_empty())
            else {
                return;
            };
            // `BeginCommit` wraps `header: ItemHeader` (field 1) -> `document: DocumentSpecifier` (field 1).
            let spec = part(request, 2)
                .and_then(|any| part(any, 2))
                .and_then(|body| part(body, 1))
                .and_then(|header| part(header, 1))
                .unwrap_or_default();
            let doc_type = number(spec, 1);
            let board_filename = part(spec, 4)
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or_default();
            let sheet_name = part(spec, 3)
                .and_then(|sp| part(sp, 2))
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or_default();
            let filename = if !board_filename.is_empty() {
                board_filename.to_owned()
            } else {
                sheet_name.to_owned()
            };
            let project_path = part(spec, 5)
                .and_then(|p| part(p, 2))
                .and_then(|b| std::str::from_utf8(b).ok())
                .unwrap_or_default()
                .to_owned();
            let mut commit = OpenCommit {
                id: id.to_owned(),
                doc_type,
                filename,
                project_path,
                docs: Vec::new(),
            };
            let mut desk = lock(&DESK);
            commit.docs = desk
                .docs
                .iter()
                .filter(|d| matches!(d.state, State::Attached) && commit_direct_match(&commit, &d.path))
                .map(|d| d.doc)
                .collect();
            desk.open_commits.push(commit);
        }
        Some("kiapi.common.commands.EndCommit") if status == 1 || status == 7 => {
            if let Some(id) = part(request, 2)
                .and_then(|any| part(any, 2))
                .and_then(|body| part(body, 1))
                .and_then(|cid| part(cid, 1))
                .and_then(|b| std::str::from_utf8(b).ok())
            {
                lock(&DESK).open_commits.retain(|c| c.id != id);
            }
        }
        _ => {}
    }
}

/// Strip Windows verbatim path prefixes (`\\?\C:\...` -> `C:\...`, `\\?\UNC\s\x` -> `\\s\x`)
/// so paths passed to Blood FFI/IPC and serialized as `doc_id` never trigger `/?/C:/...` read errors.
pub(crate) fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let Some(s) = path.to_str() else { return path };
    match strip_verbatim_str(s) {
        Some(stripped) => PathBuf::from(stripped),
        None => path,
    }
}

fn strip_verbatim_str(s: &str) -> Option<String> {
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        if rest.as_bytes().get(..4).is_some_and(|b| b.eq_ignore_ascii_case(br"UNC\")) {
            return Some(format!(r"\\{}", &rest[4..]));
        }
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return Some(rest.to_owned());
        }
    } else if let Some(rest) = s.strip_prefix("//?/") {
        if rest.as_bytes().get(..4).is_some_and(|b| b.eq_ignore_ascii_case(b"UNC/")) {
            return Some(format!("//{}", &rest[4..]));
        }
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return Some(rest.to_owned());
        }
    }
    None
}

/// Canonicalize `path` and strip any Windows `\\?\` verbatim prefix.
pub(crate) fn canonical_path(path: &Path) -> std::io::Result<PathBuf> {
    path.canonicalize().map(strip_verbatim_prefix)
}

/// Exact engine document-ID key: strips Windows verbatim prefixes and normalizes separators and
/// `.`/`..` lexically WITHOUT resolving symlinks (matching Blood `server.blood::normalize_path`).
/// Used to distinguish a host-attached canonical document (`Real.kicad_sch`) from a separate lazy
/// symlink document (`Alias.kicad_sch`) in the engine.
pub(crate) fn exact_doc_key(path: &Path) -> String {
    let raw = strip_verbatim_prefix(path.to_path_buf());
    let raw_s = raw.to_string_lossy();
    // Match Blood `server.blood::file_path`: keep literal backslashes on single-leading-slash
    // POSIX absolute paths (`/p/sub\Leaf`), while normalizing Windows drive (`C:\...`) and
    // UNC (`\\server\share\...`) separators to `/`.
    let posix_abs = raw_s.starts_with('/') && !raw_s.starts_with("//");
    let s = if posix_abs { raw_s.into_owned() } else { raw_s.replace('\\', "/") };
    let unc = s.starts_with("//");
    let rooted = s.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in s.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if !parts.is_empty() && parts.last() != Some(&"..") {
                    parts.pop();
                } else if !rooted {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    if unc {
        format!("//{}", parts.join("/"))
    } else if rooted {
        format!("/{}", parts.join("/"))
    } else {
        parts.join("/")
    }
}

/// Exact engine document-ID key for a GUI-opened document handle, preferring the path
/// registered in `DESK` (stable even if a symlink on disk is later repointed) and falling
/// back to the canonicalized `fallback_path`.
pub(crate) fn attached_doc_key(doc: u64, fallback_path: &Path) -> String {
    if let Some(p) = lock(&DESK).docs.iter().find(|d| d.doc == doc).map(|d| d.path.clone()) {
        return exact_doc_key(&p);
    }
    let c = canonical_path(fallback_path).unwrap_or_else(|_| fallback_path.to_path_buf());
    exact_doc_key(&c)
}

/// Exact engine document-ID key for a GUI document ONLY when it is currently `State::Attached`
/// in the engine. Returns `None` while `State::Waiting` (e.g. if the engine was busy at open)
/// so `Close` never masks an unhanded-over lazy engine copy.
pub(crate) fn attached_only_doc_key(doc: u64) -> Option<String> {
    lock(&DESK)
        .docs
        .iter()
        .find(|d| d.doc == doc && matches!(d.state, State::Attached))
        .map(|d| exact_doc_key(&d.path))
}

/// Offer a document to agents. `stamp` is the file from before it was read.
pub(super) fn offer(doc: u64, path: &Path, stamp: Option<Stamp>) {
    let Ok(path) = canonical_path(path) else { return };
    if !path.extension().is_some_and(|e| e == "kicad_pcb" || e == "kicad_sch") {
        return;
    }
    let entry = Entry { doc, path, stamp, compare: true, state: State::Waiting, clear: false, handed: false, claims: vec![], merges: vec![], pending_review: None };
    lock(&DESK).docs.push(entry);
}
pub(super) fn withdraw(doc: u64) {
    let mut desk = lock(&DESK);
    if desk.docs.iter().any(|d| d.doc == doc && matches!(d.state, State::Attached)) {
        desk.closed.push(doc);
        // Its sheet is one that nobody has open now.
        ring();
    }
    desk.docs.retain(|d| d.doc != doc);
}
/// The document was written here, perhaps under a new name.
pub(super) fn saved(doc: u64, path: &Path, stamp: Option<Stamp>) {
    let Ok(path) = canonical_path(path) else { return };
    let mut desk = lock(&DESK);
    let Some(d) = desk.docs.iter_mut().find(|d| d.doc == doc) else { return };
    let attached = matches!(d.state, State::Attached);
    let moved = attached && d.path != path;
    if moved || !attached {
        d.state = State::Waiting;
    }
    d.clear &= d.path == path;
    d.handed = false;
    (d.path, d.stamp, d.compare) = (path, stamp, true);
    if moved {
        desk.closed.push(doc);
    }
}
pub(super) fn saved_stamp(doc: u64) -> Option<Stamp> {
    lock(&DESK).docs.iter().find(|d| d.doc == doc)?.stamp
}

// A SaveDocument on a schematic root may write several open sheets. Check each
// changed file against the exact live writer output while still holding the
// request turn. A rejected request or a third-party rewrite must not silently
// authorize the next human save to overwrite a different version.
fn remember_api_saves(a: Api) {
    let mut desk = lock(&DESK);
    for entry in &mut desk.docs {
        if !matches!(entry.state, State::Attached) {
            continue;
        }
        let Some(stamp) = Stamp::of(&entry.path) else { continue };
        if Some(stamp) == entry.stamp {
            continue;
        }
        let Ok(bytes) = read(0, |p, n, r| unsafe {
            a.kb_doc_serialize(entry.doc, p, n, r)
        }) else { continue };
        // As the server writes it.
        let bytes = match String::from_utf8(bytes).map(super::older_words::filed) {
            Ok(Ok((text, _))) => text.into_bytes(),
            _ => continue,
        };
        if std::fs::read(&entry.path).is_ok_and(|disk| disk == bytes)
            && Stamp::of(&entry.path) == Some(stamp)
        {
            super::contents::wrote(Some(stamp), &bytes);
            entry.stamp = Some(stamp);
        }
    }
}

/// Has what agents changed in a sheet before it was opened here in this document, for what is done with it next:
/// until the engine attaches it, it is only the file, and attaching puts the agents' copy in its place. An error
/// when the engine cannot do that now; the document must not be edited, written or taken for the truth then.
pub(super) fn hand_over(doc: u64) -> Result<(), String> {
    let waits = |desk: &Desk| {
        let d = desk.docs.iter().find(|d| d.doc == doc)?;
        let open = desk.docs.iter().any(|o| o.path == d.path && matches!(o.state, State::Attached));
        // Agents work on a sheet without a document of ours only in schematics.
        (desk.server != 0 && matches!(d.state, State::Waiting) && !d.clear && !open && d.path.extension().is_some_and(|e| e == "kicad_sch"))
            .then(|| d.path.clone())
    };
    if waits(&lock(&DESK)).is_none() {
        return Ok(());
    }
    let _turn = person();
    let Some(path) = waits(&lock(&DESK)) else { return Ok(()) };
    let key = exact_doc_key(&path);
    let changed = snapshot_engine_docs()?.docs.iter().any(|d| d.kind == "sch" && (d.modified || d.open_commits > 0) && exact_doc_key(&d.path) == key);
    if changed && !prepare(library()?, false)? {
        return Err("engine is busy".into());
    }
    let mut desk = lock(&DESK);
    if let Some(d) = desk.docs.iter_mut().find(|d| d.doc == doc) {
        if !changed {
            d.clear = true;
        } else if matches!(d.state, State::Waiting) {
            return Err(format!("The changes agents made in {} cannot be taken over", path.display()));
        }
    }
    Ok(())
}
/// Whether its first revision here is not what the file has.
pub(super) fn handed(doc: u64) -> bool {
    lock(&DESK).docs.iter().any(|d| d.doc == doc && d.handed)
}
/// Whether agents can be editing this document.
pub(super) fn attached(doc: u64) -> bool {
    lock(&DESK).docs.iter().any(|d| d.doc == doc && matches!(d.state, State::Attached))
}
pub(super) fn claims(doc: u64) -> Vec<Claim> {
    let now = Instant::now();
    let desk = lock(&DESK);
    let found = desk.docs.iter().find(|d| d.doc == doc);
    found.map_or(vec![], |d| d.claims.iter().filter(|c| c.expires > now).cloned().collect())
}
/// The person ended this claim; do not show it until the next request lists them afresh.
pub(super) fn forget(doc: u64, tokens: &[u64]) {
    if let Some(d) = lock(&DESK).docs.iter_mut().find(|d| d.doc == doc) {
        d.claims.retain(|c| !tokens.contains(&c.token));
    }
}

static BELL: Mutex<u64> = Mutex::new(0);
static RUNG: Condvar = Condvar::new();
/// Something may have changed that a waiting request is waiting for.
/// Also when a sheet that agents changed is opened, given up or saved here: panes ask again then who has what unsaved.
pub(super) fn ring() {
    *lock(&BELL) += 1;
    RUNG.notify_all();
}
pub fn bell() -> u64 {
    *lock(&BELL)
}
/// Sleep until the bell rings after `seen`, or for `limit`.
pub fn wait(seen: u64, limit: Duration) {
    let bell = lock(&BELL);
    let _ = RUNG.wait_timeout_while(bell, limit, |b| *b == seen);
}

pub enum Answer {
    Reply(Vec<u8>),
    /// It waits for a change. Ask again when the bell rings, or after this long.
    Later(Duration),
}

/// Answer one `kiapi.common.ApiRequest` that first came `waited` ago. Blocks; never call it on the
/// UI thread.
pub fn answer(request: &[u8], waited: Duration) -> Result<Answer, String> {
    answer_from(request, waited, || None)
}

/// What the person asks for with a button here and the server does, such as routing the plan. The
/// edits are the person's own. Gives the answer's message. Blocks as `answer` does.
pub(crate) fn person_call(kind: &str, body: &[u8]) -> Result<Vec<u8>, String> {
    let a = library()?;
    let start = Instant::now();
    loop {
        let seen = bell();
        let turn = take(false);
        let answer = if prepare(a, false)? {
            let (server, person) = {
                let desk = lock(&DESK);
                (desk.server, desk.person.clone())
            };
            dispatch(a, server, &call(&person, kind, body), start.elapsed())?.map(|answer| (answer, person))
        } else {
            None
        };
        drop(turn);
        match answer {
            Some((Answer::Reply(bytes), person)) => {
                ring();
                return message(&bytes).map_err(|e| e.replace(&person, "the person"));
            }
            Some((Answer::Later(limit), _)) => wait(seen, limit),
            None => std::thread::sleep(Duration::from_millis(1)),
        }
    }
}
fn message(reply: &[u8]) -> Result<Vec<u8>, String> {
    match part(reply, 3) {
        Some(any) => Ok(part(any, 2).unwrap_or_default().to_vec()),
        None => {
            let why = part(reply, 2).and_then(|status| texts(status, 2).pop());
            Err(why.unwrap_or_else(|| "The engine gave no answer".into()))
        }
    }
}
/// Names an open board, as KiCad's API does.
pub(crate) fn board_spec(path: &Path) -> Vec<u8> {
    let path = canonical_path(path).unwrap_or_else(|_| strip_verbatim_prefix(path.to_owned()));
    let of = |p: Option<&std::ffi::OsStr>| p.unwrap_or_default().to_string_lossy().into_owned();
    let dir = of(path.parent().map(Path::as_os_str));
    // DOCTYPE_PCB, the file and its project's folder.
    [vec![8, 3], field(4, of(path.file_name()).as_bytes()), field(5, &field(2, dir.as_bytes()))].concat()
}

// The authenticated hub also multiplexes agents. Only the exact person
// alias on its registered connection gets the private desk identity.
fn person_request(request: &[u8], pid: u32, person: &str) -> Option<Vec<u8>> {
    let header = part(request, 1)?;
    if part(header, 2)? != format!("person:backplane-{pid}").as_bytes() {
        return None;
    }
    let rpc = kind(request)?;
    let any = part(request, 2)?;
    if matches!(
        rpc,
        "kiapi.backplane.v2.ClaimRegion" | "kiapi.backplane.v2.ClaimItems"
    ) {
        let args: Value = serde_json::from_slice(part(part(any, 2)?, 1)?).ok()?;
        if args["is_human"] != true || !Path::new(args["doc_id"].as_str()?).is_absolute() {
            return None;
        }
    }
    // SetAgentActivity records the client name as a public activity label.
    if rpc == "kiapi.backplane.coedit.SetAgentActivity" {
        return Some(request.to_vec());
    }
    let mut h = field(2, person.as_bytes());
    if let Some(token) = part(header, 1) {
        h.extend(field(1, token));
    }
    Some([field(1, &h), field(2, any)].concat())
}

pub(crate) fn rejected(reason: &str) -> Answer {
    let mut status = vec![8, 3]; // ApiStatusCode.AS_BAD_REQUEST
    status.extend(field(2, reason.as_bytes()));
    Answer::Reply(field(2, &status))
}

pub(crate) fn answer_from(
    request: &[u8],
    waited: Duration,
    active_hub: impl Fn() -> Option<u32>,
) -> Result<Answer, String> {
    let client = part(request, 1)
        .and_then(|h| part(h, 2))
        .and_then(|b| std::str::from_utf8(b).ok())
        .filter(|s| !s.is_empty())
        .unwrap_or("agent");
    let human = client.starts_with("person:backplane-");
    let a = library()?;
    // A preview works on what it carries and may take long, so it takes no turn.
    let apart = kind(request).is_some_and(|k| k.starts_with("kiapi.backplane.v2.Run"));
    loop {
        let turn = (!apart).then(|| take(false));
        let done = match prepare(a, apart) {
            Ok(true) => {
                let server = {
                    let desk = lock(&DESK);
                    if client == desk.person {
                        return Ok(rejected("Reserved editor client"));
                    }
                    desk.server
                };
                if human {
                    let person = lock(&DESK).person.clone();
                    let Some(translated) =
                        active_hub().and_then(|pid| person_request(request, pid, &person))
                    else {
                        return Ok(rejected("Human requests require the registered local hub"));
                    };
                    let result = match begin(a, server, &translated, waited)? {
                        Some(Step::Work(ticket)) => {
                            drop(turn);
                            return work(a, server, ticket);
                        }
                        Some(Step::Answered(answer)) => Some(answer),
                        None => None,
                    };
                    // Some v1 and v2 errors echo the client name. Never publish it.
                    if let Some(Answer::Reply(bytes)) = &result {
                        if part(bytes, 2).is_some_and(|status| {
                            status.windows(person.len()).any(|w| w == person.as_bytes())
                        }) {
                            return Ok(rejected("Invalid human transaction or actor"));
                        }
                    }
                    result
                } else {
                    match begin(a, server, request, waited)? {
                        Some(Step::Work(ticket)) => {
                            drop(turn);
                            return work(a, server, ticket);
                        }
                        Some(Step::Answered(answer)) => Some(answer),
                        None => None,
                    }
                }
            }
            Ok(false) => None,
            Err(e) => return Err(e),
        };
        if let Some(answer) = done {
            if !apart {
                if let Answer::Reply(bytes) = &answer {
                    record_commit_lifecycle(request, bytes);
                }
                if kind(request) == Some("kiapi.common.commands.SaveDocument")
                    && matches!(answer, Answer::Reply(_))
                {
                    remember_api_saves(a);
                }
                if matches!(kind(request), Some("kiapi.backplane.v2.SetReviewFocus" | "kiapi.backplane.v2.ClearReviewFocus"))
                    && let Answer::Reply(bytes) = &answer
                    && let Ok(state) = review_reply(bytes)
                    && state["ok"] == true
                    && let Some(path) = state["doc_id"].as_str()
                    && let Some(d) = lock(&DESK).docs.iter_mut().find(|d| d.path == Path::new(path))
                {
                    // This runs inside the turn. Two concurrent callers cannot
                    // install an older revision over a newer one.
                    d.pending_review = Some(state);
                }
                list_claims(a, client);
            }
            drop(turn);
            if matches!(answer, Answer::Reply(_)) {
                ring();
            }
            return Ok(answer);
        }
        // Another client's preview has the server. The person must not wait for it.
        drop(turn);
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Start the server and attach what is open. False when the server is busy. The desk is free while
/// Blood works, so the UI can always ask about a document.
fn prepare(a: Api, apart: bool) -> Result<bool, String> {
    let (server, closed) = {
        let mut desk = lock(&DESK);
        if desk.server == 0 {
            let name = format!("person-{}", crate::editors::library::uuid().text());
            let mut server = 0;
            status("start agent server", unsafe { a.kb_ipc_new(name.as_ptr(), name.len(), &mut server) })?;
            if let Ok(file) = kicad_blood_sys::library_path() && let Some(file) = file.to_str() {
                let file = file.strip_prefix(r"\\?\").unwrap_or(file);
                let _ = unsafe { a.ipc_package(server, file.as_ptr(), file.len()) };
            }
            // Without one the engine says so to the agent that asks for a run.
            let ngspice = crate::editors::schematic_dialogs::find_ngspice().ok().and_then(|p| p.to_str().map(str::to_owned)).unwrap_or_default();
            let _ = unsafe { a.ipc_sim(server, ngspice.as_ptr(), ngspice.len()) };
            (desk.server, desk.person) = (server, name);
        }
        (desk.server, desk.closed.clone())
    };
    let detach = |doc: u64| {
        let done = unsafe { a.kb_ipc_detach(server, doc) } != KB_E_BUSY;
        if done {
            let mut desk = lock(&DESK);
            desk.closed.retain(|d| *d != doc);
            clear_detached_commit(&mut desk, doc);
        }
        done
    };
    if !closed.into_iter().all(detach) {
        return Ok(false);
    }
    if apart {
        return Ok(true);
    }
    let docs: Vec<u64> = lock(&DESK).docs.iter().map(|d| d.doc).collect();
    for doc in docs {
        let (path, attach) = {
            let desk = lock(&DESK);
            let Some(d) = desk.docs.iter().find(|d| d.doc == doc) else { continue };
            let attach = matches!(d.state, State::Waiting);
            // When the same file is being opened again, the old one goes first.
            let twin = desk.docs.iter().any(|o| o.path == d.path && matches!(o.state, State::Attached));
            if (attach && twin) || !(attach || d.compare && matches!(d.state, State::Attached)) {
                continue;
            }
            (d.path.clone(), attach)
        };
        if attach {
            let Some(name) = path.to_str() else { continue };
            // Only a sheet can have been changed before it was opened here. This may build its scene.
            let sheet = path.extension().is_some_and(|e| e == "kicad_sch");
            let revision = || {
                if !sheet {
                    return Ok(0);
                }
                let mut info = kicad_ffi_Info::default();
                status("info", unsafe { a.kb_doc_info(doc, &mut info) }).map(|()| info.revision)
            };
            // Agents may have changed this sheet as the file was before somebody else wrote it. The document that
            // takes that over is not based on the file read here, and must not be saved over it unasked.
            if sheet && lock(&DESK).docs.iter().any(|d| d.doc == doc && !d.clear) {
                let docs = match snapshot_engine_docs() {
                    Ok(snap) => snap.docs,
                    Err(e) if e == "engine is busy" => return Ok(false),
                    Err(e) => return Err(e),
                };
                let key = exact_doc_key(&path);
                let based = docs.iter().find(|d| (d.modified || d.open_commits > 0) && exact_doc_key(&d.path) == key).and_then(|d| d.file);
                let mut desk = lock(&DESK);
                if let Some((len, ns)) = based
                    && let Some(d) = desk.docs.iter_mut().find(|d| d.doc == doc)
                    && !d.stamp.is_some_and(|s| s.is(len, ns))
                {
                    d.stamp = Some(Stamp::past(len, ns));
                }
            }
            let was = revision();
            let code = unsafe { a.kb_ipc_attach(server, doc, name.as_ptr(), name.len()) };
            if code == KB_E_BUSY {
                return Ok(false);
            }
            if let Err(e) = status("attach", code) {
                eprintln!("{name} is not served to agents: {e}");
                continue;
            }
            let now = revision();
            let mut desk = lock(&DESK);
            let Some(d) = desk.docs.iter_mut().find(|d| d.doc == doc) else {
                desk.closed.push(doc);
                continue;
            };
            d.state = State::Attached;
            d.handed |= was != now;
            ring();
        }
        // The server notes the file's size and time when it attaches, and when it next sees a
        // document that was saved here. Compare after that with what was really read or written.
        if dispatch(a, server, &call("", "kiapi.common.commands.Ping", &[]), Duration::ZERO)?.is_none() {
            return Ok(false);
        }
        let now = Stamp::of(&path);
        let mut desk = lock(&DESK);
        let Some(d) = desk.docs.iter_mut().find(|d| d.doc == doc) else { continue };
        d.compare = false;
        if now.is_none() || now != d.stamp {
            d.state = State::Changed;
            d.claims.clear();
            desk.closed.push(doc);
            drop(desk);
            if !detach(doc) {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// What the engine makes of a request in its turn.
enum Step {
    Answered(Answer),
    /// A simulation, which `work` runs or looks up. It takes no turn.
    Work(u64),
}

/// `None` when the server is busy.
fn dispatch(a: Api, server: u64, request: &[u8], waited: Duration) -> Result<Option<Answer>, String> {
    Ok(match begin(a, server, request, waited)? {
        Some(Step::Answered(answer)) => Some(answer),
        Some(Step::Work(ticket)) => Some(work(a, server, ticket)?),
        None => None,
    })
}

/// Runs or looks up a simulation. The engine waits for the simulator as long as the request says, and answers others
/// meanwhile: never call it with the turn that they need.
fn work(a: Api, server: u64, ticket: u64) -> Result<Answer, String> {
    let mut len = 0;
    status("simulation", unsafe { a.ipc_work(server, ticket, &mut len) }.ok_or("The engine runs no simulations")?)?;
    watch_simulations(a, server);
    fetch(a, server, ticket, len)
}

/// Holds the runs to their limits while there are any: the agent that started one may be gone.
fn watch_simulations(a: Api, server: u64) {
    static WATCHED: Mutex<bool> = Mutex::new(false);
    let mut watched = lock(&WATCHED);
    if *watched {
        return;
    }
    *watched = std::thread::Builder::new()
        .name("simulations".into())
        .spawn(move || {
            loop {
                let mut running = 0;
                let code = unsafe { a.ipc_sim_tick(server, &mut running) };
                if code != Some(KB_E_BUSY) && running == 0 {
                    // One that began since has its own call waiting for the lock.
                    let mut watched = lock(&WATCHED);
                    let code = unsafe { a.ipc_sim_tick(server, &mut running) };
                    if code != Some(KB_E_BUSY) && running == 0 {
                        *watched = false;
                        return;
                    }
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        })
        .is_ok();
}

/// Stops what agents simulate, as the program ends.
pub(crate) fn end_simulations() {
    let server = lock(&DESK).server;
    if server != 0 && let Ok(a) = library() {
        let _ = unsafe { a.ipc_sim_end(server) };
    }
}

fn begin(a: Api, server: u64, request: &[u8], waited: Duration) -> Result<Option<Step>, String> {
    let (mut reply, mut len, mut retry) = (0, 0, 0);
    let waited = waited.as_millis() as u64;
    let code = unsafe {
        a.kb_ipc_dispatch(server, request.as_ptr(), request.len(), waited, &mut reply, &mut len, &mut retry)
    };
    if code == KB_E_BUSY {
        return Ok(None);
    }
    if code == KB_WORK as i32 {
        return Ok(Some(Step::Work(reply)));
    }
    status("agent request", code)?;
    if retry > 0 {
        return Ok(Some(Step::Answered(Answer::Later(Duration::from_millis(retry)))));
    }
    fetch(a, server, reply, len).map(|answer| Some(Step::Answered(answer)))
}

fn fetch(a: Api, server: u64, reply: u64, len: u64) -> Result<Answer, String> {
    // Another request may have the server for a moment; the reply waits.
    loop {
        let mut busy = false;
        let bytes = read(len, |p, n, r| unsafe {
            let code = a.kb_ipc_reply(server, reply, p, n, r);
            busy = code == KB_E_BUSY;
            code
        });
        if !busy {
            return bytes.map(Answer::Reply);
        }
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// A separate, bounded view of the agents' notices. Never consume GetNotices.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct MergeNotice {
    pub actor: String,
    pub kind: String,
    pub item: String,
    pub revision: u64,
}

impl super::Document {
    pub(crate) fn merge_history(&self) -> Vec<MergeNotice> {
        let handle = self.engine.handle();
        lock(&DESK).docs.iter().find(|d| d.doc == handle)
            .map(|d| d.merges.clone()).unwrap_or_default()
    }
}

fn record(history: &mut Vec<MergeNotice>, notices: Vec<MergeNotice>) {
    let skip = notices.len().saturating_sub(64);
    for notice in notices.into_iter().skip(skip) {
        if !history.contains(&notice) {
            history.push(notice);
        }
    }
    history.drain(..history.len().saturating_sub(64));
}

fn list_claims(a: Api, client: &str) {
    let (server, person, docs) = {
        let desk = lock(&DESK);
        let docs: Vec<_> = desk.docs.iter().filter(|d| matches!(d.state, State::Attached)).map(|d| (d.doc, d.path.clone())).collect();
        (desk.server, desk.person.clone(), docs)
    };
    for (doc, path) in docs {
        // Read before replying, even if the agent will immediately clear its queue.
        // A different client may have released the hold on an earlier edit.
        let mut actors = vec![client.to_owned()];
        if let Some(d) = lock(&DESK).docs.iter().find(|d| d.doc == doc) {
            for (i, n) in d.merges.iter().enumerate() {
                if n.kind == "deferred" && !actors.contains(&n.actor)
                    && !d.merges[i+1..].iter().any(|m| m.actor == n.actor && m.item == n.item) {
                    actors.push(n.actor.clone());
                }
            }
        }
        for actor in actors {
            let Ok(raw) = read(0, |p, n, r| unsafe {
                a.kb_notices(doc, actor.as_ptr(), actor.len(), 0, p, n, r)
            }) else { continue };
            let Ok(rows) = serde_json::from_slice::<Vec<MergeNotice>>(&raw) else { continue };
            if !rows.is_empty() {
                if let Some(d) = lock(&DESK).docs.iter_mut().find(|d| d.doc == doc) {
                    record(&mut d.merges, rows);
                }
            }
        }
        let input = json!({ "doc_id": path }).to_string();
        let request = call(&person, "kiapi.backplane.v2.ListClaims", &field(1, input.as_bytes()));
        let Ok(Some(Answer::Reply(reply))) = dispatch(a, server, &request, Duration::ZERO) else { continue };
        let Some(claims) = read_claims(&reply) else { continue };
        if let Some(d) = lock(&DESK).docs.iter_mut().find(|d| d.doc == doc) {
            d.claims = claims;
        }
    }
}

fn read_claims(reply: &[u8]) -> Option<Vec<Claim>> {
    let body = part(part(reply, 3)?, 2)?;
    let value: Value = serde_json::from_slice(part(body, 1)?).ok()?;
    let now = Instant::now();
    let claim = |c: &Value| {
        let area = |r: &Value| {
            let at = |k: &str| r[k].as_i64().map(mm);
            Some([at("x1")?, at("y1")?, at("x2")?, at("y2")?])
        };
        Some(Claim {
            token: c["token"].as_u64()?,
            actor: c["actor_id"].as_str()?.to_owned(),
            human: c["human"].as_bool()?,
            uuids: c["uuids"].as_array()?.iter().filter_map(|u| u.as_str().map(str::to_owned)).collect(),
            areas: c["regions"].as_array()?.iter().filter_map(area).collect(),
            expires: now + Duration::from_millis(c["expires_in_ms"].as_u64()?),
        })
    };
    value["claims"].as_array()?.iter().map(claim).collect()
}

// Just enough protobuf to name a request and read a JSON answer.

fn varint(mut n: u64, out: &mut Vec<u8>) {
    while n > 127 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}
pub(crate) fn field(number: u64, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 12);
    varint(number << 3 | 2, &mut out);
    varint(data.len() as u64, &mut out);
    out.extend_from_slice(data);
    out
}
fn call(client: &str, kind: &str, body: &[u8]) -> Vec<u8> {
    let any = [field(1, format!("type.googleapis.com/{kind}").as_bytes()), field(2, body)].concat();
    [field(1, &field(2, client.as_bytes())), field(2, &any)].concat()
}
/// The last number with this field number, 0 when there is none.
pub(crate) fn number(b: &[u8], number: u64) -> u64 {
    let mut found = 0;
    each(b, |n, value, _| if n == number { found = value });
    found
}
/// All texts with this field number.
pub(crate) fn texts(b: &[u8], number: u64) -> Vec<String> {
    let mut found = vec![];
    each(b, |n, _, data| if n == number { found.extend(data.map(|d| String::from_utf8_lossy(d).into_owned())) });
    found
}
/// Every field until the first that cannot be read: its number, then its value or its bytes.
fn each<'a>(mut b: &'a [u8], mut see: impl FnMut(u64, u64, Option<&'a [u8]>)) {
    fn int(b: &mut &[u8]) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (&c, rest) = b.split_first()?;
            *b = rest;
            n |= u64::from(c & 127) << shift;
            if c < 128 {
                return Some(n);
            }
        }
        None
    }
    while !b.is_empty() {
        let Some(key) = int(&mut b) else { return };
        let len = match key & 7 {
            0 => {
                let Some(value) = int(&mut b) else { return };
                see(key >> 3, value, None);
                continue;
            }
            1 => 8,
            2 => match int(&mut b).and_then(|n| usize::try_from(n).ok()) {
                Some(n) => n,
                None => return,
            },
            5 => 4,
            _ => return,
        };
        let Some((data, rest)) = b.split_at_checked(len) else { return };
        b = rest;
        if key & 7 == 2 {
            see(key >> 3, 0, Some(data));
        }
    }
}
/// The last length-delimited field with this number.
pub(crate) fn part(mut b: &[u8], number: u64) -> Option<&[u8]> {
    fn int(b: &mut &[u8]) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (&c, rest) = b.split_first()?;
            *b = rest;
            n |= u64::from(c & 127) << shift;
            if c < 128 {
                return Some(n);
            }
        }
        None
    }
    let mut found = None;
    while !b.is_empty() {
        let key = int(&mut b)?;
        let len = match key & 7 {
            0 => {
                int(&mut b)?;
                continue;
            }
            1 => 8,
            2 => usize::try_from(int(&mut b)?).ok()?,
            5 => 4,
            _ => return None,
        };
        let (data, rest) = b.split_at_checked(len)?;
        b = rest;
        if key == number << 3 | 2 {
            found = Some(data);
        }
    }
    found
}
pub(crate) fn kind(request: &[u8]) -> Option<&str> {
    let url = std::str::from_utf8(part(part(request, 2)?, 1)?).ok()?;
    Some(url.rsplit('/').next().unwrap_or(url))
}

#[cfg(test)]
mod tests {
    use super::*;

    // Exercise the actual attached desktop server, including sheets it
    // discovers itself. No live project is used as a save destination.
    #[test]
    #[ignore = "isolated process with KB_TEST_QPP_DIR and real Blood library"]
    fn schematic_commit_covers_child_sheet() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = PathBuf::from(std::env::var_os("KB_TEST_QPP_DIR").unwrap());
        for file in std::fs::read_dir(dir).unwrap() {
            let file = file.unwrap();
            if file.path().extension().is_some_and(|e| e == "kicad_sch") {
                std::fs::copy(file.path(), tmp.path().join(file.file_name())).unwrap();
            }
        }
        let root = tmp.path().join("quad_power_profiler.kicad_sch");
        let power = tmp.path().join("power.kicad_sch");
        let before = std::fs::read(&power).unwrap();
        let _root = crate::engine::Document::open(&root).unwrap();
        let _child = std::env::var_os("KB_ATTACH_CHILD")
            .map(|_| crate::engine::Document::open(&power).unwrap());
        let rpc = |name: &str, body: &[u8]| {
            let req = call("agent:hierarchy", &format!("kiapi.common.commands.{name}"), body);
            let Answer::Reply(reply) = answer(&req, Duration::ZERO).unwrap() else { panic!("busy") };
            assert!(part(&reply, 2).unwrap().starts_with(&[8, 1]), "{name}: {:?}", String::from_utf8_lossy(&reply));
            part(&reply, 3).and_then(|r| part(r, 2)).unwrap_or_default().to_vec()
        };
        let root_doc = field(1, &[8, 1]);
        let header = field(1, &root_doc);
        let child = [vec![8, 1], field(3, &field(2, b"power.kicad_sch"))].concat();
        let child_header = field(1, &field(1, &child));
        let marker = b"DESKTOP_COMMIT_CHILD";
        for action in [2, 1] {
            let tx = rpc("BeginCommit", &header);
            assert!(_root.served());
            if let Some(child) = &_child {
                assert!(child.served());
            }
            let query = [child_header.clone(), vec![16, 35]].concat();
            let items = rpc("GetItems", &query);
            let any = part(&items, 3).unwrap();
            let symbol = part(any, 2).unwrap();
            let mut changed = field(1, part(symbol, 1).unwrap());
            changed.extend(field(2, part(symbol, 2).unwrap()));
            changed.extend(field(3, part(symbol, 3).unwrap()));
            changed.extend(field(8, &field(3, &field(5, marker))));
            let item = [field(1, part(any, 1).unwrap()), field(2, &changed)].concat();
            rpc("UpdateItems", &[child_header.clone(), field(2, &item)].concat());
            let end = [field(1, part(&tx, 1).unwrap()), vec![16, action], field(4, &root_doc)].concat();
            rpc("EndCommit", &end);
            rpc("SaveDocument", &root_doc);
            let saved = std::fs::read(&power).unwrap();
            if action == 2 {
                assert!(before == saved, "CMA_DROP leaked a child edit into SaveDocument");
            } else {
                assert!(saved.windows(marker.len()).any(|v| v == marker), "missing child edit");
            }
        }
    }

    #[test]
    #[ignore = "isolated KiCad API server, KB_TEST_BOARD with footprints or symbols and real Blood library"]
    fn api_save_then_external_rewrite() {
        use crate::engine::{Document, Edit};
        use std::fs;
        // A board of KiCad 9 with a table is written without the id that the table has here.
        let filed = |doc: &mut Document| crate::engine::older_words::filed(doc.text().unwrap()).unwrap().0;
        let tmp = tempfile::tempdir().unwrap();
        let source = PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
        let path = tmp.path().join(source.file_name().unwrap());
        let (item_kind, doc_kind) = if path.extension().unwrap() == "kicad_sch" {
            ("symbol", 1)
        } else {
            ("footprint", 3)
        };
        fs::copy(&source, &path).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let item = doc.scene().unwrap().items().iter()
            .find(|i| doc.kind(i.id).is_ok_and(|(k, locked)| k == item_kind && !locked))
            .unwrap().id;
        let movement = Edit::Move { ids: vec![item], delta: [0.25, 0.] };
        doc.apply(&movement).unwrap();
        let req = call("agent:save", "kiapi.common.commands.SaveDocument", &field(1, &[8, doc_kind]));
        assert!(matches!(answer(&req, Duration::ZERO).unwrap(), Answer::Reply(_)));
        assert_eq!(fs::read(&path).unwrap(), filed(&mut doc).as_bytes());
        assert!(!doc.written_elsewhere());
        // The person's save has nothing to write, so the agent's next one is not refused.
        doc.save_changed().unwrap();
        doc.apply(&movement).unwrap();
        assert!(matches!(answer(&req, Duration::ZERO).unwrap(), Answer::Reply(_)));
        assert_eq!(fs::read(&path).unwrap(), filed(&mut doc).as_bytes());
        doc.apply(&movement).unwrap();
        doc.save().unwrap();
        doc.apply(&movement).unwrap();
        let replacement = tmp.path().join("replacement");
        fs::copy(&source, &replacement).unwrap();
        fs::remove_file(&path).unwrap();
        fs::rename(replacement, &path).unwrap();
        assert!(doc.written_elsewhere());
        assert!(doc.save().unwrap_err().contains("changed on disk"));
        assert!(doc.dirty());
        assert_eq!(fs::read(&source).unwrap(), fs::read(&path).unwrap());
        let copy = tmp.path().join("recovered").with_extension(path.extension().unwrap());
        doc.save_as(&copy).unwrap();
        assert_eq!(fs::read(copy).unwrap(), filed(&mut doc).as_bytes());
        assert!(!doc.dirty());
    }

    #[test]
    fn notice_history_survives_repeated_reads_and_is_bounded() {
        let mut history = vec![];
        let row = |revision| MergeNotice { actor: "agent".into(), kind: "deferred".into(), item: "a".into(), revision };
        record(&mut history, vec![row(0), row(0)]);
        assert_eq!(history.len(), 1);
        record(&mut history, (1..=100).map(row).collect());
        assert_eq!(history.len(), 64);
        assert_eq!(history.last(), Some(&row(100)));
    }

    #[test]
    fn requests_are_named_and_answers_read() {
        let request = call("agent:a", "kiapi.backplane.v2.RunSketchRoute", &field(1, b"{}"));
        assert_eq!(kind(&request), Some("kiapi.backplane.v2.RunSketchRoute"));
        assert_eq!(kind(&request[..request.len() - 1]), None);
        assert_eq!(part(part(&request, 1).unwrap(), 2), Some(&b"agent:a"[..]));
        let long = "x".repeat(300);
        assert_eq!(part(&field(9, long.as_bytes()), 9), Some(long.as_bytes()));
        let json = r#"{"claims":[{"token":3,"actor_id":"a","human":false,"uuids":["u"],
            "regions":[{"x1":1000000,"y1":0,"x2":2000000,"y2":5000000,"layer_mask":1}],"expires_in_ms":50}]}"#;
        let reply = field(3, &field(2, &field(1, json.as_bytes())));
        let claims = read_claims(&reply).unwrap();
        assert_eq!((claims[0].token, claims[0].areas[0]), (3, [1., 0., 2., 5.]));
    }

    #[test]
    fn the_person_goes_before_waiting_agents_and_may_nest() {
        use std::sync::{Arc, mpsc};
        let order = Arc::new(Mutex::new(vec![]));
        let first = person();
        let nested = person();
        let (tx, rx) = mpsc::channel();
        let spawn = |who: &'static str| {
            let (order, tx) = (order.clone(), tx.clone());
            std::thread::spawn(move || {
                tx.send(()).unwrap();
                let _turn = take(who == "person");
                order.lock().unwrap().push(who);
            })
        };
        let agent = spawn("agent");
        rx.recv().unwrap();
        let other = spawn("person");
        // Other tests' people may be waiting as well.
        while !lock(&TURNS).people.contains(&other.thread().id()) {
            std::thread::yield_now();
        }
        drop(nested);
        assert!(order.lock().unwrap().is_empty());
        drop(first);
        agent.join().unwrap();
        other.join().unwrap();
        assert_eq!(*order.lock().unwrap(), ["person", "agent"]);
    }
}

/// KiCad v1 DeleteItems for one held board item. Only used in an isolated test process.
#[cfg(all(test, target_os = "linux"))]
pub(crate) fn test_delete_held(uuid: &str) {
    let board = field(1, &field(1, &[8, 3]));
    let item = field(2, &field(1, uuid.as_bytes()));
    let request = call("agent-layout", "kiapi.common.commands.DeleteItems", &[board, item].concat());
    let Answer::Reply(reply) = answer(&request, Duration::ZERO).unwrap() else {
        panic!("expected a deferred delete reply");
    };
    let body = part(part(&reply, 3).unwrap(), 2).unwrap();
    let row = part(body, 3).unwrap();
    assert!(row.ends_with(&[16, 100]), "expected IDS_DEFERRED: {reply:?}");
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod takeover_tests {
    use super::*;

    #[test]
    fn only_registered_person_alias_is_translated() {
        let args = field(1, br#"{"doc_id":"/board","is_human":true}"#);
        let client = "person:backplane-123";
        for rpc in [
            "kiapi.backplane.v2.ClaimRegion",
            "kiapi.backplane.v2.ClaimItems",
        ] {
            let request = call(client, rpc, &args);
            let trusted = person_request(&request, 123, "private").unwrap();
            assert_eq!(part(part(&trusted, 1).unwrap(), 2), Some(&b"private"[..]));
            assert!(person_request(&request, 124, "private").is_none());
            assert!(person_request(&call("agent:x", rpc, &args), 123, "private").is_none());
            let agent = field(1, br#"{"doc_id":"/board"}"#);
            assert!(person_request(&call(client, rpc, &agent), 123, "private").is_none());
        }
        for rpc in [
            "kiapi.common.commands.SaveDocument",
            "kiapi.common.commands.UpdateItems",
            "kiapi.backplane.v2.UndoActor",
            "kiapi.backplane.v2.RedoActor",
        ] {
            let request = call(client, rpc, &args);
            assert_eq!(
                person_request(&request, 123, "private").unwrap(),
                call("private", rpc, &args)
            );
            assert!(person_request(&request, 321, "private").is_none());
        }
    }

    #[test]
    #[ignore = "isolated process with KB_TEST_BOARD and Blood library"]
    fn registered_hub_preempts_over_nng() {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        let path = PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let original = doc.text().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("editor.sock");
        let bridge = crate::ipc::IpcBridge::start(Some(sock.clone())).unwrap();
        let connect = || {
            let mut stream = UnixStream::connect(&sock).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            stream.write_all(b"\0SP\0\0\x30\0\0").unwrap();
            let mut reply = [0; 8];
            stream.read_exact(&mut reply).unwrap();
            assert_eq!(&reply, b"\0SP\0\0\x31\0\0");
            stream
        };
        let claim = |stream: &mut UnixStream, client: &str, human: bool| {
            let input = json!({"doc_id":path,"is_human":human,
                "bbox_nm":{"x1":0,"y1":0,"x2":50000,"y2":50000}});
            let req = call(
                client,
                "kiapi.backplane.v2.ClaimRegion",
                &field(1, input.to_string().as_bytes()),
            );
            stream.write_all(&[1]).unwrap();
            stream
                .write_all(&((req.len() + 4) as u64).to_be_bytes())
                .unwrap();
            stream.write_all(&[128, 0, 0, 1]).unwrap();
            stream.write_all(&req).unwrap();
            let mut header = [0; 9];
            stream.read_exact(&mut header).unwrap();
            let n = u64::from_be_bytes(header[1..].try_into().unwrap()) as usize;
            let mut bytes = vec![0; n];
            stream.read_exact(&mut bytes).unwrap();
            let result = part(&bytes[4..], 3)
                .and_then(|any| part(any, 2))
                .and_then(|v| part(v, 1));
            result.map(|data| serde_json::from_slice::<Value>(data).unwrap())
        };
        let pid = std::process::id();
        let who = format!("person:backplane-{pid}");
        let mut untrusted = connect();
        let token = claim(&mut untrusted, "agent:test", false).unwrap()["token"].clone();
        assert!(token.is_number());
        let private = lock(&DESK).person.clone();
        assert!(claim(&mut untrusted, &private, true).is_none());
        bridge
            .in_process_client()
            .set_takeover_hub(Some(pid))
            .unwrap();
        assert!(claim(&mut untrusted, &who, true).is_none());
        let mut trusted = connect();
        assert!(claim(&mut trusted, "agent:test", true).is_none());
        crate::ipc::set_trusted_hub_pid(Some(pid));
        let result = claim(&mut trusted, &who, true).unwrap();
        assert_eq!(result["preempted"], json!([token]));
        assert!(doc.claims().iter().any(|c| c.human));
        crate::ipc::set_trusted_hub_pid(None);
        assert!(claim(&mut trusted, &who, true).is_none());
        assert!(claim(&mut trusted, &who, false).is_none());
        assert_eq!(doc.text().unwrap(), original);
    }

    #[test]
    fn open_commit_lifecycle_tracks_begin_and_end_commit() {
        // Without the server other tests start, which would answer for itself.
        let _turn = person();
        let server = std::mem::take(&mut lock(&DESK).server);
        let dir = tempfile::tempdir().unwrap();
        let board = dir.path().join("board.kicad_pcb");
        let other = dir.path().join("other.kicad_pcb");
        let sch = dir.path().join("sheet.kicad_sch");
        std::fs::write(&board, "").unwrap();
        std::fs::write(&other, "").unwrap();
        std::fs::write(&sch, "").unwrap();

        let spec = [
            vec![8, 3],
            field(4, b"board.kicad_pcb"),
            field(5, &field(2, dir.path().to_str().unwrap().as_bytes())),
        ]
        .concat();
        // Real `BeginCommit` wraps `header: ItemHeader` (field 1) -> `document: DocumentSpecifier` (field 1).
        let begin_req = call(
            "agent:tx",
            "kiapi.common.commands.BeginCommit",
            &field(1, &field(1, &spec)),
        );
        let ok_reply = |ty: &str, body: &[u8]| {
            [
                field(2, &[8, 1]),
                field(3, &[field(1, ty.as_bytes()), field(2, body)].concat()),
            ]
            .concat()
        };
        let commit_id = field(1, b"tx-commit-test-1");
        let begin_ok = ok_reply("kiapi.common.commands.BeginCommitResponse", &field(1, &commit_id));
        record_commit_lifecycle(&begin_req, &begin_ok);
        assert!(has_any_open_commit());
        assert!(has_open_commit(&board));
        assert!(!has_open_commit(&other));
        assert!(!has_open_commit(&sch));

        let end_req = call(
            "agent:tx",
            "kiapi.common.commands.EndCommit",
            &[field(1, &commit_id), vec![16, 1]].concat(),
        );
        // BAD_REQUEST keeps the commit open.
        record_commit_lifecycle(&end_req, &field(2, &[8, 3]));
        assert!(has_open_commit(&board));
        // AS_OK removes the commit.
        record_commit_lifecycle(&end_req, &ok_reply("kiapi.common.commands.EndCommitResponse", &[]));
        assert!(!has_open_commit(&board));

        // Detaching an unrelated sibling schematic (or a child) must NOT clear root's open commit;
        // detaching the owner handle itself clears it.
        let sch_b = dir.path().join("other.kicad_sch");
        std::fs::write(&sch_b, "").unwrap();
        let (h_a, h_b) = (900_001, 900_002);
        {
            let mut desk = lock(&DESK);
            desk.docs.push(Entry {
                doc: h_a,
                path: canonical_path(&sch).unwrap(),
                stamp: None,
                compare: false,
                state: State::Attached,
                claims: vec![],
                merges: vec![],
                pending_review: None,
                clear: false,
                handed: false,
            });
            desk.docs.push(Entry {
                doc: h_b,
                path: canonical_path(&sch_b).unwrap(),
                stamp: None,
                compare: false,
                state: State::Attached,
                claims: vec![],
                merges: vec![],
                pending_review: None,
                clear: false,
                handed: false,
            });
        }
        let sch_spec = [
            vec![8, 1],
            field(3, &field(2, b"sheet.kicad_sch")),
            field(5, &field(2, dir.path().to_str().unwrap().as_bytes())),
        ]
        .concat();
        let sch_begin = call(
            "agent:tx",
            "kiapi.common.commands.BeginCommit",
            &field(1, &field(1, &sch_spec)),
        );
        let sch_cid = field(1, b"tx-sch-owner-1");
        record_commit_lifecycle(
            &sch_begin,
            &ok_reply("kiapi.common.commands.BeginCommitResponse", &field(1, &sch_cid)),
        );
        assert!(has_open_commit(&sch));
        // Detaching sibling B leaves A's commit intact.
        clear_detached_commit(&mut lock(&DESK), h_b);
        assert!(has_open_commit(&sch));
        // Detaching owner A clears A's commit.
        clear_detached_commit(&mut lock(&DESK), h_a);
        assert!(!has_open_commit(&sch));
        lock(&DESK).docs.retain(|d| d.doc != h_a && d.doc != h_b);
        lock(&DESK).server = server;
    }
}

pub(crate) fn take_review(path: &Path) -> Option<Value> {
    let mut desk = lock(&DESK);
    if desk.docs.iter().all(|d| d.pending_review.is_none()) {
        return None;
    }
    let canonical = canonical_path(path).ok()?;
    desk.docs.iter_mut().find(|d| d.path == canonical)?.pending_review.take()
}

fn review_reply(bytes: &[u8]) -> Result<Value, String> {
    if let Some(json) = part(bytes, 3).and_then(|b| part(b, 2)).and_then(|b| part(b, 1)) {
        return serde_json::from_slice(json).map_err(|e| e.to_string());
    }
    Err(part(bytes, 2).and_then(|status| part(status, 2))
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .unwrap_or_else(|| "The engine did not return review state".into()))
}

/// Use the same revision, actor and subscription state as KiCad API clients.
/// As with answer(), call on a worker only.
pub(crate) fn review_state(cmd: &str, actor: &str, params: Value) -> Result<Value, String> {
    let request = call(actor, &format!("kiapi.backplane.v2.{cmd}"), &field(1, params.to_string().as_bytes()));
    let start = Instant::now();
    loop {
        let seen = bell();
        match answer(&request, start.elapsed())? {
            Answer::Reply(bytes) => return review_reply(&bytes),
            Answer::Later(limit) => wait(seen, limit),
        }
    }
}

#[test]
#[ignore = "isolated process with KB_TEST_BOARD and Blood library with review support"]
fn review_revision_and_pending_focus() {
    use crate::ipc::review::{SET,GET,CLEAR};
    let path = PathBuf::from(std::env::var_os("KB_TEST_BOARD").unwrap());
    let mut doc = crate::engine::Document::open(&path).unwrap();
    let original = doc.text().unwrap();
    let actor = "agent:review";
    let spec = json!({"nets":["GND*"],"refs":["U1"],"dim_others":0.18});
    let set = review_state(SET,actor,json!({"doc_id":"pcb","spec":spec,"if_revision":0})).unwrap();
    assert_eq!(set["revision"],1);
    assert_eq!(set["spec"],spec);
    assert_eq!(take_review(&path),Some(set.clone()));
    assert_eq!(review_state(GET,actor,json!({"doc_id":path})).unwrap(),set);
    assert_eq!(review_state(CLEAR,actor,json!({"if_revision":0})).unwrap()["ok"],false);
    assert!(take_review(&path).is_none());
    let cleared=review_state(CLEAR,actor,json!({"if_revision":1})).unwrap();
    assert_eq!(cleared["revision"],2);
    assert!(cleared["spec"].is_null());
    assert_eq!(take_review(&path),Some(cleared));
    assert_eq!(original,doc.text().unwrap());
    assert!(!doc.dirty());
}

#[test]
fn strip_verbatim_prefix_handles_drive_unc_and_plain_paths() {
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from(r"\\?\C:\bp\proj\channel.kicad_sch")),
        PathBuf::from(r"C:\bp\proj\channel.kicad_sch")
    );
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\proj\board.kicad_pcb")),
        PathBuf::from(r"\\server\share\proj\board.kicad_pcb")
    );
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from(r"\\?\unc\server\share\board.kicad_pcb")),
        PathBuf::from(r"\\server\share\board.kicad_pcb")
    );
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from("//?/C:/bp/proj/channel.kicad_sch")),
        PathBuf::from("C:/bp/proj/channel.kicad_sch")
    );
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from("/home/user/proj/channel.kicad_sch")),
        PathBuf::from("/home/user/proj/channel.kicad_sch")
    );
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from(r"C:\bp\proj\channel.kicad_sch")),
        PathBuf::from(r"C:\bp\proj\channel.kicad_sch")
    );
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from(r"\\?\C:\測試\board.kicad_pcb")),
        PathBuf::from(r"C:\測試\board.kicad_pcb")
    );
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from("//?/C:/測試/board.kicad_pcb")),
        PathBuf::from("C:/測試/board.kicad_pcb")
    );
    assert_eq!(
        strip_verbatim_prefix(PathBuf::from(r"\\?\Volume{01234567}\board.kicad_pcb")),
        PathBuf::from(r"\\?\Volume{01234567}\board.kicad_pcb")
    );
}

#[test]
fn exact_doc_key_preserves_symlink_alias_and_normalizes_separators() {
    assert_eq!(
        exact_doc_key(Path::new("/p/alias/../alias/Child.kicad_sch")),
        "/p/alias/Child.kicad_sch"
    );
    assert_ne!(
        exact_doc_key(Path::new("/p/alias/Child.kicad_sch")),
        exact_doc_key(Path::new("/p/real/Child.kicad_sch"))
    );
    assert_eq!(
        exact_doc_key(Path::new(r"\\?\C:\bp\proj\Child.kicad_sch")),
        "C:/bp/proj/Child.kicad_sch"
    );
    assert_eq!(
        exact_doc_key(Path::new(r"\\?\UNC\server\share\proj\board.kicad_pcb")),
        "//server/share/proj/board.kicad_pcb"
    );
    // Literal backslash on POSIX absolute path stays distinct from slash separator.
    assert_eq!(
        exact_doc_key(Path::new(r"/p/sub\Leaf.kicad_sch")),
        r"/p/sub\Leaf.kicad_sch"
    );
    assert_ne!(
        exact_doc_key(Path::new(r"/p/sub\Leaf.kicad_sch")),
        exact_doc_key(Path::new("/p/sub/Leaf.kicad_sch"))
    );
}

#[test]
fn parse_engine_docs_requires_core_fields_and_allows_older_optional_fields() {
    let empty = parse_engine_docs(&json!({"documents": []})).unwrap();
    assert!(empty.docs.is_empty());
    assert!(empty.has_open_commits);

    let older = json!({"documents": [{"doc_id": "/p/a.kicad_sch", "kind": "sch", "modified": true}]});
    let parsed = parse_engine_docs(&older).unwrap();
    assert!(!parsed.has_open_commits);
    assert_eq!(parsed.docs.len(), 1);
    assert_eq!(parsed.docs[0].path, PathBuf::from("/p/a.kicad_sch"));
    assert!(parsed.docs[0].modified);
    assert_eq!(parsed.docs[0].file, None);

    let full = json!({"documents": [{"doc_id": "/p/b.kicad_sch", "kind": "sch", "seq": 4, "modified": false, "open_commits": 2, "file_len": 123, "file_ns": 456}]});
    let parsed = parse_engine_docs(&full).unwrap();
    assert!(parsed.has_open_commits);
    assert_eq!(parsed.docs[0].open_commits, 2);
    assert_eq!(parsed.docs[0].file, Some((123, 456)));

    for bad in [
        json!({"documents": [{"kind": "sch", "modified": true}]}),
        json!({"documents": [{"doc_id": "/p/a.kicad_sch", "modified": true}]}),
        json!({"documents": [{"doc_id": "/p/a.kicad_sch", "kind": "sch"}]}),
        json!({"documents": [{"doc_id": "/p/a.kicad_sch", "kind": "sch", "modified": "yes"}]}),
        json!({"documents": [{"doc_id": "/p/a.kicad_sch", "kind": "sch", "modified": false, "open_commits": 0}, {"doc_id": "/p/b.kicad_sch", "kind": "sch", "modified": false}]}),
        json!({"documents": [{"doc_id": "/p/a.kicad_sch", "kind": "sch", "modified": false, "open_commits": null}]}),
        json!({"documents": [{"doc_id": "/p/a.kicad_sch", "kind": "sch", "modified": false, "file_len": 123}]}),
        json!({"documents": [{"doc_id": "/p/a.kicad_sch", "kind": "sch", "modified": false, "file_ns": 456}]}),
        json!({"documents": [{"doc_id": "/p/a.kicad_sch", "kind": "sch", "modified": false, "file_len": 123, "file_ns": null}]}),
    ] {
        assert!(parse_engine_docs(&bad).is_err(), "expected error for {bad}");
    }
}

#[test]
#[ignore = "needs libkicad_blood"]
fn current_variant_distinguishes_same_basename_boards_and_toggles_override() {
    let tmp = tempfile::tempdir().unwrap();
    let dir_a = tmp.path().join("A");
    let dir_b = tmp.path().join("B");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    let board = |vname: &str| {
        format!(
            r#"(kicad_pcb
	(version 20260206)
	(generator "pcbnew")
	(generator_version "10.0")
	(general (thickness 1.6))
	(paper "A4")
	(layers (0 "F.Cu" signal) (2 "B.Cu" signal))
	(setup)
	(variants (variant (name "{vname}") (description "")))
	(net 0 "")
	(footprint "R"
		(layer "F.Cu")
		(uuid "11111111-1111-1111-1111-111111111111")
		(at 10 10)
		(attr smd)
	)
)
"#
        )
    };
    let path_a = dir_a.join("main.kicad_pcb");
    let path_b = dir_b.join("main.kicad_pcb");
    std::fs::write(&path_a, board("VarA")).unwrap();
    std::fs::write(&path_b, board("VarB")).unwrap();

    let mut doc_a = crate::engine::Document::open(&path_a).unwrap();
    let mut doc_b = crate::engine::Document::open(&path_b).unwrap();
    // Attach both documents to the shared agent server.
    let key_a = attached_doc_key(doc_a.handle(), &path_a);
    let key_b = attached_doc_key(doc_b.handle(), &path_b);
    let set_var = |key: &str, vname: &str| {
        let spec = [vec![8, 3], field(4, key.as_bytes())].concat();
        let body = [field(1, &spec), field(2, vname.as_bytes())].concat();
        let req = call("agent:var", "kiapi.common.commands.SetCurrentVariant", &body);
        let Answer::Reply(reply) = answer(&req, Duration::ZERO).unwrap() else {
            panic!("busy");
        };
        assert!(
            part(&reply, 2).unwrap().starts_with(&[8, 1]),
            "SetCurrentVariant({key}, {vname}) failed: {:?}",
            String::from_utf8_lossy(&reply)
        );
    };
    set_var(&key_a, "VarA");
    set_var(&key_b, "VarB");

    let id_a = doc_a.find("11111111-1111-1111-1111-111111111111").unwrap();
    let id_b = doc_b.find("11111111-1111-1111-1111-111111111111").unwrap();

    // Passing active_variant=None queries GetCurrentVariant under the turn using the full path.
    assert!(doc_a.toggle_footprint_attr(&[id_a], crate::engine::FootprintAttr::ExcludeFromBom, None).unwrap());
    assert!(doc_b.toggle_footprint_attr(&[id_b], crate::engine::FootprintAttr::ExcludeFromBom, None).unwrap());

    let root_a = crate::editors::sexpr::parse(&doc_a.text().unwrap()).unwrap();
    let root_b = crate::editors::sexpr::parse(&doc_b.text().unwrap()).unwrap();
    let fp_a = root_a.all("footprint").find(|f| f.arg(0) == "R").unwrap();
    let fp_b = root_b.all("footprint").find(|f| f.arg(0) == "R").unwrap();

    assert!(crate::engine::blood::quick_edits::effective_fp_attr(fp_a, crate::engine::FootprintAttr::ExcludeFromBom, Some("VarA")));
    assert!(!crate::engine::blood::quick_edits::effective_fp_attr(fp_a, crate::engine::FootprintAttr::ExcludeFromBom, None));
    assert_eq!(fp_a.get("variant").unwrap().get("name").unwrap().arg(0), "VarA");

    assert!(crate::engine::blood::quick_edits::effective_fp_attr(fp_b, crate::engine::FootprintAttr::ExcludeFromBom, Some("VarB")));
    assert!(!crate::engine::blood::quick_edits::effective_fp_attr(fp_b, crate::engine::FootprintAttr::ExcludeFromBom, None));
    assert_eq!(fp_b.get("variant").unwrap().get("name").unwrap().arg(0), "VarB");
}

#[test]
#[ignore = "needs libkicad_blood"]
fn current_variant_on_shared_child_uses_owning_schematic_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root_a = tmp.path().join("RootA.kicad_sch");
    let root_b = tmp.path().join("RootB.kicad_sch");
    let child = tmp.path().join("Child.kicad_sch");
    let make_root = |uuid: &str, vname: &str| {
        format!(
            r#"(kicad_sch
	(version 20260206)
	(generator "eeschema")
	(generator_version "10.0")
	(uuid "{uuid}")
	(paper "A4")
	(variants (variant (name "{vname}") (description "")))
	(lib_symbols)
	(sheet (at 10 10) (size 20 20) (uuid "cccccccc-0000-0000-0000-000000000001")
		(property "Sheetname" "Child" (at 10 9 0))
		(property "Sheetfile" "Child.kicad_sch" (at 10 31 0))
	)
)
"#
        )
    };
    let child_text = r#"(kicad_sch
	(version 20260206)
	(generator "eeschema")
	(generator_version "10.0")
	(uuid "dddddddd-0000-0000-0000-000000000001")
	(paper "A4")
	(lib_symbols
		(symbol "Device:R" (symbol "R_1_1"))
	)
	(symbol
		(lib_id "Device:R")
		(at 20 20 0)
		(unit 1)
		(in_bom yes)
		(on_board yes)
		(dnp no)
		(uuid "eeeeeeee-0000-0000-0000-000000000001")
		(property "Reference" "R1" (at 20 18 0))
		(property "Value" "10k" (at 20 22 0))
		(instances
			(project "RootA" (path "/aaaaaaaa-0000-0000-0000-000000000001/cccccccc-0000-0000-0000-000000000001" (reference "R1") (unit 1)))
			(project "RootB" (path "/bbbbbbbb-0000-0000-0000-000000000001/cccccccc-0000-0000-0000-000000000001" (reference "R1") (unit 1)))
		)
	)
)
"#;
    std::fs::write(&root_a, make_root("aaaaaaaa-0000-0000-0000-000000000001", "VarA")).unwrap();
    std::fs::write(&root_b, make_root("bbbbbbbb-0000-0000-0000-000000000001", "VarB")).unwrap();
    std::fs::write(&child, child_text).unwrap();

    let _doc_a = crate::engine::Document::open(&root_a).unwrap();
    let _doc_b = crate::engine::Document::open(&root_b).unwrap();
    let mut doc_c = crate::engine::Document::open(&child).unwrap();
    let set_var = |fname: &str, vname: &str| {
        let spec = [vec![8, 1], field(4, fname.as_bytes())].concat();
        let body = [field(1, &spec), field(2, vname.as_bytes())].concat();
        let req = call("agent:sch_var", "kiapi.common.commands.SetCurrentVariant", &body);
        let Answer::Reply(reply) = answer(&req, Duration::ZERO).unwrap() else {
            panic!("busy");
        };
        assert!(
            part(&reply, 2).unwrap().starts_with(&[8, 1]),
            "SetCurrentVariant({fname}, {vname}) failed: {:?}",
            String::from_utf8_lossy(&reply)
        );
    };
    set_var("RootA.kicad_sch", "VarA");
    set_var("RootB.kicad_sch", "VarB");

    let id_r1 = doc_c.find("eeeeeeee-0000-0000-0000-000000000001").unwrap();
    let path_a = "/aaaaaaaa-0000-0000-0000-000000000001/cccccccc-0000-0000-0000-000000000001";
    let path_b = "/bbbbbbbb-0000-0000-0000-000000000001/cccccccc-0000-0000-0000-000000000001";

    // Toggling DNP on Child under RootA queries RootA's active variant ("VarA") and writes only path_a.
    assert!(doc_c.toggle_symbol_attr(&[id_r1], crate::engine::SymbolAttr::Dnp, Some(path_a), Some(&root_a), None).unwrap());
    // Toggling DNP on Child under RootB queries RootB's active variant ("VarB") and writes only path_b.
    assert!(doc_c.toggle_symbol_attr(&[id_r1], crate::engine::SymbolAttr::Dnp, Some(path_b), Some(&root_b), None).unwrap());

    let parsed = crate::editors::sexpr::parse(&doc_c.text().unwrap()).unwrap();
    let sym = parsed.all("symbol").next().unwrap();
    assert!(crate::engine::blood::quick_edits::effective_symbol_attr(sym, crate::engine::SymbolAttr::Dnp, Some(path_a), Some("VarA")));
    assert!(!crate::engine::blood::quick_edits::effective_symbol_attr(sym, crate::engine::SymbolAttr::Dnp, Some(path_a), None));
    assert!(crate::engine::blood::quick_edits::effective_symbol_attr(sym, crate::engine::SymbolAttr::Dnp, Some(path_b), Some("VarB")));
    assert!(!crate::engine::blood::quick_edits::effective_symbol_attr(sym, crate::engine::SymbolAttr::Dnp, Some(path_b), None));
}

#[test]
fn resolve_schematic_basename_fallback_requires_unique_intended_root() {
    let doc_a = EngineDoc {
        path: PathBuf::from("/proj/A/main.kicad_sch"),
        kind: "sch".into(),
        seq: 0,
        modified: false,
        open_commits: 0,
        file: None,
    };
    let doc_b = EngineDoc {
        path: PathBuf::from("/proj/B/main.kicad_sch"),
        kind: "sch".into(),
        seq: 0,
        modified: false,
        open_commits: 0,
        file: None,
    };
    let key_a = exact_doc_key(&doc_a.path);
    let key_b = exact_doc_key(&doc_b.path);

    // 1. Only A/main open, querying A/main -> allowed.
    assert_eq!(
        check_unique_schematic_basename(std::slice::from_ref(&doc_a), &key_a, "main.kicad_sch").unwrap(),
        "main.kicad_sch"
    );
    // 2. Only A/main open, querying B/main -> refused (catches missing B).
    assert!(check_unique_schematic_basename(std::slice::from_ref(&doc_a), &key_b, "main.kicad_sch").is_err());
    // 3. Both A/main and B/main open, querying B/main -> refused (ambiguous basename).
    assert!(check_unique_schematic_basename(&[doc_a, doc_b], &key_b, "main.kicad_sch").is_err());
}
