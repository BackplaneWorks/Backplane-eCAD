//! What keeps work safe beside saving it: copies of unsaved documents for after a crash, the `.lck` file by which
//! KiCad sees that a document is open, and the files that belong to one which is saved under another name.
//!
//! Nothing here knows of a document or a window. `write_snapshot` and `LockGuard::acquire` wait for the disk, so they
//! are for a worker thread; a pane tells by `Snapshots::due` when to take a text.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

type R<T> = Result<T, String>;

fn named<T>(path: &Path, result: io::Result<T>) -> R<T> {
    result.map_err(|e| format!("{}: {e}", path.display()))
}
fn digest(bytes: &[u8]) -> String {
    <sha2::Sha256 as sha2::Digest>::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}
/// The file by one name, whatever links lead to it, also when it is gone.
fn whole(path: &Path) -> PathBuf {
    let plain = |p: &Path| crate::engine::agents::canonical_path(p).ok();
    plain(path)
        .or_else(|| {
            let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
            Some(plain(dir)?.join(path.file_name()?))
        })
        .or_else(|| std::path::absolute(path).ok())
        .unwrap_or_else(|| path.to_owned())
}

// ---- Copies for after a crash

const FOLDER: &str = "backplane-ecad-recovery";

/// A copy of a document with changes that no save has.
#[derive(Clone, Debug, PartialEq)]
pub struct Recovery {
    /// The document it is of.
    pub document: PathBuf,
    /// The copy. It can be opened as it is, and is as the document was when it was written.
    pub snapshot: PathBuf,
    pub at: SystemTime,
    /// The document is no longer the file that the changes were made to, or is gone: both are worth a look.
    pub document_changed: bool,
}
impl Recovery {
    pub fn bytes(&self) -> R<Vec<u8>> {
        named(&self.snapshot, fs::read(&self.snapshot))
    }
}

/// Where the copies are: a folder for each project in the person's cache folder, never in the project.
#[derive(Clone, Debug)]
pub struct Store {
    root: PathBuf,
}
impl Store {
    pub fn at(root: PathBuf) -> Self {
        Self { root }
    }
    pub fn of_person() -> R<Self> {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute());
        let os = if cfg!(target_os = "macos") { Os::Mac } else if cfg!(windows) { Os::Windows } else { Os::Other };
        Ok(Self::at(cache_folder(os, &var).ok_or("There is no cache folder to keep recovery copies in")?.join(FOLDER)))
    }
    /// The folder of a document's project, and what the names of its files there begin with.
    fn place(&self, document: &Path) -> (PathBuf, String) {
        let name = document.file_name().unwrap_or_default().to_string_lossy();
        let project = document.parent().unwrap_or(Path::new("")).to_string_lossy();
        // Two that differ only by letters which a disk may not tell apart are still two.
        (self.root.join(&digest(project.as_bytes())[..32]), format!("{}-{name}", &digest(name.as_bytes())[..8]))
    }

    /// Keeps `bytes`, the document as it stands with what is unsaved, in place of the copy before. A crash at any
    /// point leaves that one or this one, whole.
    pub fn write_snapshot(&self, document: &Path, bytes: &[u8]) -> R<PathBuf> {
        let document = whole(document);
        let (dir, name) = self.place(&document);
        private_folder(&self.root)?;
        private_folder(&dir)?;
        let sum = digest(bytes);
        let (note, ending) = (dir.join(format!("{name}.json")), document.extension().unwrap_or_default().to_string_lossy().into_owned());
        // Named for what it holds: the note always tells of a copy that is complete. The ending lets it be opened.
        let file = format!("{name}.{}.{ending}", &sum[..16]);
        let snapshot = dir.join(&file);
        named(&snapshot, crate::engine::write_atomic(&snapshot, bytes))?;
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64;
        let base = fs::read(&document).ok().map(|b| digest(&b));
        let text = json!({ "version": 1, "document": document.to_string_lossy(), "snapshot": file, "sha256": sum, "base_sha256": base, "at_ms": at });
        named(&note, crate::engine::write_atomic(&note, text.to_string().as_bytes()))?;
        remove_copies(&dir, &name, Some(&file));
        Ok(snapshot)
    }
    /// The copy of a document, unless the document holds the same by now or the copy is damaged.
    pub fn find_recovery(&self, document: &Path) -> Option<Recovery> {
        let document = whole(document);
        let (dir, name) = self.place(&document);
        let note: Value = serde_json::from_slice(&fs::read(dir.join(format!("{name}.json"))).ok()?).ok()?;
        if note["version"] != 1 || note["document"].as_str() != Some(&*document.to_string_lossy()) {
            return None;
        }
        // A file of that folder, whatever the note says.
        let file = note["snapshot"].as_str().filter(|f| f.starts_with(&name) && !f.contains(['/', '\\']))?;
        let (snapshot, sum) = (dir.join(file), note["sha256"].as_str()?);
        if digest(&fs::read(&snapshot).ok()?) != sum {
            return None;
        }
        let now = fs::read(&document).ok().map(|b| digest(&b));
        if now.as_deref() == Some(sum) {
            return None;
        }
        Some(Recovery {
            document_changed: now.is_none() || now.as_deref() != note["base_sha256"].as_str(),
            document,
            snapshot,
            at: UNIX_EPOCH + Duration::from_millis(note["at_ms"].as_u64().unwrap_or(0)),
        })
    }
    /// After a save, or when the person does not want the copy.
    pub fn clear_recovery(&self, document: &Path) -> R<()> {
        let (dir, name) = self.place(&whole(document));
        let note = dir.join(format!("{name}.json"));
        match fs::remove_file(&note) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(format!("{}: {e}", note.display())),
            _ => {}
        }
        remove_copies(&dir, &name, None);
        // Only when nothing else is in it.
        let _ = fs::remove_dir(&dir);
        Ok(())
    }
}

/// The same in the person's own folder.
pub fn write_snapshot(document: &Path, bytes: &[u8]) -> R<PathBuf> {
    Store::of_person()?.write_snapshot(document, bytes)
}
pub fn find_recovery(document: &Path) -> Option<Recovery> {
    Store::of_person().ok()?.find_recovery(document)
}
pub fn clear_recovery(document: &Path) -> R<()> {
    Store::of_person()?.clear_recovery(document)
}

#[derive(Clone, Copy)]
enum Os {
    Mac,
    Windows,
    Other,
}
fn cache_folder(os: Os, var: &dyn Fn(&str) -> Option<PathBuf>) -> Option<PathBuf> {
    match os {
        Os::Mac => var("HOME").map(|h| h.join("Library/Caches")),
        Os::Windows => var("LOCALAPPDATA"),
        Os::Other => var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache"))),
    }
}
/// For this person only: a design may be nobody else's business.
fn private_folder(dir: &Path) -> R<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    named(dir, builder.create(dir))
}
fn remove_copies(dir: &Path, name: &str, but: Option<&str>) {
    let begins = format!("{name}.");
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        // The note of this document, and those of others, stay.
        if file.starts_with(&begins) && file != format!("{name}.json") && Some(file.as_str()) != but {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// When to take the next copy of each document.
#[derive(Default)]
pub struct Snapshots {
    last: HashMap<PathBuf, (Instant, u64)>,
}
impl Snapshots {
    /// Between two copies of one document.
    pub const EVERY: Duration = Duration::from_secs(60);

    /// Whether a document with unsaved changes at `revision` needs a copy now. Counts it as taken when so.
    pub fn due(&mut self, document: &Path, revision: u64, now: Instant) -> bool {
        match self.last.get(document) {
            Some((at, seen)) if *seen == revision || now.saturating_duration_since(*at) < Self::EVERY => false,
            _ => {
                self.last.insert(document.to_owned(), (now, revision));
                true
            }
        }
    }
    /// It was saved or closed, or its copy could not be written: the next change is due at once.
    pub fn forget(&mut self, document: &Path) {
        self.last.remove(document);
    }
}

// ---- The lock file of KiCad

/// Who has a document open, as its lock file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub user: String,
    pub host: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockError {
    /// Another program has it open, or had when it crashed: KiCad's file does not tell. The person decides.
    Held(Holder),
    /// There can be no lock file, as on a disk that is only read. No reason not to open the document.
    Unavailable(String),
}
impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Held(h) => write!(f, "Already open by '{}' at '{}'", h.user, h.host),
            Self::Unavailable(why) => f.write_str(why),
        }
    }
}

const OURS: &str = "backplane-ecad";

/// Holds `~name.kicad_pcb.lck` beside a document for as long as a view of it is open. It is advice, nothing is
/// kept from writing: KiCad asks before it opens the document too. All guards of one document in this process are
/// one lock.
///
/// KiCad takes a lock of the same person on the same machine for one it left itself, unless another KiCad runs, so
/// the name in ours says which program it is. Meant for the documents and not for the `.kicad_pro`: our own API
/// server reports a lock on that as a foreign one.
#[derive(Clone, Debug)]
pub struct LockGuard(#[allow(dead_code)] Arc<Held>);

#[derive(Debug)]
struct Held {
    path: PathBuf,
    token: String,
    file: Option<Locked>,
}
/// A file with the system's own lock on it, which ends with this process however that ends.
#[derive(Debug)]
struct Locked(File);
impl Drop for Locked {
    fn drop(&mut self) {
        // Closing it is not enough: a program that is being started has a copy of it for a moment.
        let _ = self.0.unlock();
    }
}
static HELD: Mutex<Vec<(PathBuf, Weak<Held>)>> = Mutex::new(vec![]);

impl LockGuard {
    pub fn acquire(document: &Path) -> Result<Self, LockError> {
        Self::take(document, false)
    }
    /// The same when the person opens it all the same. Still refused while a program is known to hold it.
    pub fn take_over(document: &Path) -> Result<Self, LockError> {
        Self::take(document, true)
    }
    /// Where the lock of a document is.
    pub fn path_of(document: &Path) -> PathBuf {
        document.with_file_name(format!("~{}.lck", document.file_name().unwrap_or_default().to_string_lossy()))
    }

    fn take(document: &Path, over: bool) -> Result<Self, LockError> {
        let path = Self::path_of(&whole(document));
        let mut all = HELD.lock().unwrap_or_else(|e| e.into_inner());
        all.retain(|(_, held)| held.strong_count() > 0);
        if let Some(held) = all.iter().find(|(p, _)| *p == path).and_then(|(_, held)| held.upgrade()) {
            return Ok(Self(held));
        }
        let held = Arc::new(Held::take(&path, over)?);
        all.push((path, Arc::downgrade(&held)));
        Ok(Self(held))
    }
}
impl Held {
    fn take(path: &Path, over: bool) -> Result<Self, LockError> {
        let unavailable = |e: io::Error| LockError::Unavailable(format!("{}: {e}", path.display()));
        for _ in 0..10 {
            // Never through a link that someone put there.
            if path.is_symlink() {
                return Err(LockError::Unavailable(format!("{} is a link", path.display())));
            }
            let mut file = File::options().read(true).write(true).create(true).truncate(false).open(path).map_err(unavailable)?;
            match file.try_lock() {
                Ok(()) => {}
                Err(fs::TryLockError::WouldBlock) => {
                    return Err(LockError::Held(content(&mut file).map(|(holder, _)| holder).unwrap_or_else(unknown)));
                }
                // Some network disks have no such locks.
                Err(fs::TryLockError::Error(e)) => return Err(unavailable(e)),
            }
            let mut locked = Locked(file);
            let file = &mut locked.0;
            let before = content(file);
            // Its last holder may have removed it between the two.
            if !still_there(path, file) {
                continue;
            }
            let (user, host) = (user(), host());
            match before {
                // One of ours on this machine holds the system's lock while it lives, so that one is dead.
                Some((holder, app)) if app == OURS && holder.host == host => {}
                Some((holder, _)) if !over => return Err(LockError::Held(holder)),
                _ => {}
            }
            let token = digest(format!("{}{:?}{:?}", std::process::id(), SystemTime::now(), Instant::now()).as_bytes())[..32].to_owned();
            let text = json!({ "hostname": host, "username": format!("{user} (Backplane-eCAD)"), "app": OURS, "token": token }).to_string();
            file.set_len(0).and_then(|()| file.rewind()).and_then(|()| file.write_all(text.as_bytes())).and_then(|()| file.flush()).map_err(unavailable)?;
            return Ok(Self { path: path.to_owned(), token, file: Some(locked) });
        }
        Err(LockError::Held(unknown()))
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        // KiCad writes its own name into it when the person opens the document there all the same.
        let ours = self.file.as_mut().and_then(|f| raw(&mut f.0)).is_some_and(|v| v["token"] == *self.token);
        let there = self.file.as_ref().is_some_and(|f| still_there(&self.path, &f.0));
        if cfg!(windows) {
            // An open file cannot be removed there.
            self.file = None;
        }
        if ours && there {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn raw(file: &mut File) -> Option<Value> {
    let mut text = String::new();
    file.rewind().ok()?;
    file.take(1 << 16).read_to_string(&mut text).ok()?;
    serde_json::from_str(&text).ok()
}
/// Who wrote it, and with what program. `None` for a new one.
fn content(file: &mut File) -> Option<(Holder, String)> {
    if file.metadata().ok()?.len() == 0 {
        return None;
    }
    let Some(v) = raw(file) else { return Some((unknown(), String::new())) };
    let of = |key: &str| v[key].as_str().unwrap_or_default().to_owned();
    Some((Holder { user: of("username"), host: of("hostname") }, of("app")))
}
fn unknown() -> Holder {
    Holder { user: "unknown".into(), host: "unknown".into() }
}
#[cfg(unix)]
fn still_there(path: &Path, file: &File) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |m: io::Result<fs::Metadata>| m.ok().map(|m| (m.dev(), m.ino()));
    id(fs::symlink_metadata(path)).is_some_and(|there| Some(there) == id(file.metadata()))
}
// An open file cannot be replaced there.
#[cfg(not(unix))]
fn still_there(path: &Path, _: &File) -> bool {
    path.is_file()
}
fn user() -> String {
    ["USER", "USERNAME", "LOGNAME"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty())).unwrap_or_else(|| "unknown".into())
}
fn host() -> String {
    #[cfg(unix)]
    {
        let mut name = [0u8; 256];
        // SAFETY: the buffer is ours and its length is given, less one for the end.
        if unsafe { libc::gethostname(name.as_mut_ptr().cast(), name.len() - 1) } == 0 {
            return name.split(|b| *b == 0).next().map(|n| String::from_utf8_lossy(n).into_owned()).unwrap_or_default();
        }
        String::new()
    }
    #[cfg(not(unix))]
    std::env::var("COMPUTERNAME").unwrap_or_default()
}

// ---- Save As

/// Takes along what belongs to a document that was saved under another name: the project, the rules, the routing
/// plan, and what Backplane keeps beside it. What is there already stays as it is. Gives the files it made.
pub fn copy_companions(old: &Path, new: &Path) -> R<Vec<PathBuf>> {
    let beside = |of: &Path, end: &str| {
        let mut name = of.as_os_str().to_owned();
        name.push(end);
        PathBuf::from(name)
    };
    let mut pairs: Vec<_> = ["kicad_pro", "kicad_dru", "kicad_plan", "backplane.json"].iter().map(|end| (old.with_extension(end), new.with_extension(end))).collect();
    // `board.kicad_pcb.backplane.json`, of the one document.
    pairs.push((beside(old, ".backplane.json"), beside(new, ".backplane.json")));
    let (mut made, mut failed) = (vec![], vec![]);
    for (from, to) in pairs {
        if !from.is_file() || to.symlink_metadata().is_ok() {
            continue;
        }
        match copy_new(&from, &to) {
            Ok(true) => made.push(to),
            Ok(false) => {}
            Err(e) => failed.push(format!("{}: {e}", to.display())),
        }
    }
    if failed.is_empty() { Ok(made) } else { Err(failed.join("; ")) }
}
/// Whole or not at all, and never over a file that someone else made meanwhile, which is false.
fn copy_new(from: &Path, to: &Path) -> io::Result<bool> {
    let mut bytes = fs::read(from)?;
    if to.extension().is_some_and(|e| e == "kicad_pro") {
        bytes = renamed_project(bytes, from, to);
    }
    let mut file = tempfile::NamedTempFile::new_in(to.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new(".")))?;
    file.write_all(&bytes)?;
    // Not its protection: the copy is there to be worked on.
    let mut mode = fs::metadata(from)?.permissions();
    if mode.readonly() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            mode.set_mode(mode.mode() | 0o200);
        }
        #[cfg(not(unix))]
        #[allow(clippy::permissions_set_readonly_false)]
        mode.set_readonly(false);
    }
    file.as_file().set_permissions(mode)?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(to) {
        Ok(_) => Ok(true),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e.error),
    }
}
/// A project names its own file. All else stays as it was written.
fn renamed_project(bytes: Vec<u8>, from: &Path, to: &Path) -> Vec<u8> {
    let quoted = |p: &Path| Some(serde_json::to_string(p.file_name()?.to_str()?).unwrap_or_default());
    let (Some(was), Some(is)) = (quoted(from), quoted(to)) else { return bytes };
    let Ok(text) = std::str::from_utf8(&bytes) else { return bytes };
    let entry = regex::Regex::new(&format!(r#"("filename"\s*:\s*){}"#, regex::escape(&was))).expect("the name is escaped");
    entry.replace(text, |c: &regex::Captures| format!("{}{is}", &c[1])).into_owned().into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(dir: &Path) -> Vec<String> {
        let mut all: Vec<String> = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        all.sort();
        all
    }

    #[test]
    fn a_crash_leaves_the_last_whole_copy() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().join("project");
        fs::create_dir(&project).unwrap();
        let board = project.join("a.kicad_pcb");
        fs::write(&board, "saved").unwrap();
        let store = Store::at(dir.path().join("cache").join(FOLDER));
        assert_eq!(store.find_recovery(&board), None);
        store.write_snapshot(&board, b"edit 1").unwrap();
        let copy = store.write_snapshot(&board, b"edit 2").unwrap();
        // Nothing of it is in the project, and only the last one is kept.
        assert_eq!(files(&project), ["a.kicad_pcb"]);
        let folder = copy.parent().unwrap();
        assert!(folder.starts_with(dir.path().join("cache")) && files(folder).len() == 2, "{:?}", files(folder));
        assert_eq!(copy.extension().unwrap(), "kicad_pcb");
        let found = store.find_recovery(&board).unwrap();
        assert_eq!((found.bytes().unwrap(), found.snapshot.clone(), found.document_changed), (b"edit 2".to_vec(), copy.clone(), false));
        assert!(found.at.elapsed().unwrap() < Duration::from_secs(60));
        // By another name of the same file.
        assert_eq!(store.find_recovery(&project.join("../project/a.kicad_pcb")), Some(found));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(folder), mode(&copy)), (0o700, 0o600));
        }
        // A copy that was being written when it ended is nobody's.
        fs::write(folder.join(".blood-1-0.tmp"), "edi").unwrap();
        fs::write(folder.join(copy.file_name().unwrap().to_string_lossy().replace("kicad_pcb", "x")), "other").unwrap();
        assert_eq!(store.find_recovery(&board).unwrap().bytes().unwrap(), b"edit 2");
        // Someone wrote the board since, or removed it.
        fs::write(&board, "pulled").unwrap();
        assert!(store.find_recovery(&board).unwrap().document_changed);
        fs::remove_file(&board).unwrap();
        assert!(store.find_recovery(&board).unwrap().document_changed);
        // Saved: there is nothing to recover, also when it ended before the copy was cleared.
        fs::write(&board, "edit 2").unwrap();
        assert_eq!(store.find_recovery(&board), None);
        // Damaged: better none than a broken one.
        fs::write(&board, "saved").unwrap();
        fs::write(&copy, "edit").unwrap();
        assert_eq!(store.find_recovery(&board), None);
    }

    #[test]
    fn copies_of_different_documents_stay_apart() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::at(dir.path().join("cache"));
        let all: Vec<PathBuf> = ["one/a.kicad_pcb", "two/a.kicad_pcb", "one/a.kicad_sch", "one/b.kicad_pcb"].map(|f| dir.path().join(f)).into();
        for path in &all {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "saved").unwrap();
            store.write_snapshot(path, path.to_string_lossy().as_bytes()).unwrap();
        }
        store.clear_recovery(&all[0]).unwrap();
        store.clear_recovery(&all[0]).unwrap();
        assert_eq!(store.find_recovery(&all[0]), None);
        for path in &all[1..] {
            assert_eq!(store.find_recovery(path).unwrap().bytes().unwrap(), path.to_string_lossy().as_bytes());
            store.clear_recovery(path).unwrap();
        }
        assert!(files(&dir.path().join("cache")).is_empty());
        assert!(store.write_snapshot(&all[0], b"").is_err(), "an empty text is no copy");
        assert_eq!(store.find_recovery(&all[0]), None);
    }

    #[test]
    fn copies_go_to_the_cache_folder_of_each_system() {
        let var = |name: &str| match name {
            "HOME" => Some("/home/user".into()),
            "LOCALAPPDATA" => Some("C:/Local".into()),
            _ => None,
        };
        assert_eq!(cache_folder(Os::Mac, &var), Some("/home/user/Library/Caches".into()));
        assert_eq!(cache_folder(Os::Windows, &var), Some("C:/Local".into()));
        assert_eq!(cache_folder(Os::Other, &var), Some("/home/user/.cache".into()));
        assert_eq!(cache_folder(Os::Other, &|n| (n == "XDG_CACHE_HOME").then(|| "/cache".into())), Some("/cache".into()));
        assert_eq!(cache_folder(Os::Mac, &|_| None), None);
    }

    #[test]
    fn a_copy_is_due_after_a_change_and_a_while() {
        let (mut all, start) = (Snapshots::default(), Instant::now());
        let (a, b) = (Path::new("a"), Path::new("b"));
        let later = |s| start + Duration::from_secs(s);
        assert!(all.due(a, 1, start) && all.due(b, 1, start));
        assert!(!all.due(a, 2, later(59)));
        assert!(all.due(a, 2, later(60)));
        assert!(!all.due(a, 2, later(600)), "nothing changed");
        assert!(all.due(a, 3, later(600)));
        all.forget(a);
        assert!(all.due(a, 4, later(601)) && !all.due(b, 1, later(601)));
    }

    #[test]
    fn a_lock_is_as_kicad_writes_it_and_goes_with_its_last_guard() {
        let dir = tempfile::tempdir().unwrap();
        let board = dir.path().join("a.kicad_pcb");
        fs::write(&board, "").unwrap();
        let lock = dir.path().join("~a.kicad_pcb.lck");
        let one = LockGuard::acquire(&board).unwrap();
        let two = LockGuard::acquire(&dir.path().join("./a.kicad_pcb")).unwrap();
        assert_eq!(LockGuard::path_of(&board), lock);
        if cfg!(unix) {
            let v: Value = serde_json::from_slice(&fs::read(&lock).unwrap()).unwrap();
            assert_eq!(v["hostname"], host());
            // Not the bare name, which KiCad would take for a lock of its own.
            assert!(v["username"].as_str().unwrap().starts_with(&user()) && v["username"] != user());
        }
        // Another program that looks, as the KiCad of Backplane does.
        let other = File::options().read(true).write(true).open(&lock).unwrap();
        assert!(other.try_lock().is_err());
        drop(other);
        drop(one);
        assert!(lock.exists());
        drop(two);
        assert!(!lock.exists());
        drop(LockGuard::acquire(&board).unwrap());
        assert_eq!(files(dir.path()), ["a.kicad_pcb"]);
    }

    #[test]
    fn a_lock_of_someone_else_is_told_and_kept() {
        let dir = tempfile::tempdir().unwrap();
        let sheet = dir.path().join("a.kicad_sch");
        let lock = LockGuard::path_of(&sheet);
        let kicad = json!({ "hostname": "bench", "username": "sam" }).to_string();
        fs::write(&lock, &kicad).unwrap();
        let held = LockGuard::acquire(&sheet).unwrap_err();
        assert_eq!(held, LockError::Held(Holder { user: "sam".into(), host: "bench".into() }));
        assert_eq!(held.to_string(), "Already open by 'sam' at 'bench'");
        assert_eq!(fs::read_to_string(&lock).unwrap(), kicad);
        // The person opens it all the same, and then KiCad does so too: that one is not removed.
        let ours = LockGuard::take_over(&sheet).unwrap();
        if cfg!(unix) {
            assert_ne!(fs::read_to_string(&lock).unwrap(), kicad);
            fs::write(&lock, &kicad).unwrap();
            drop(ours);
            assert_eq!(fs::read_to_string(&lock).unwrap(), kicad);
        }
        // Held by a program that runs: nobody takes that over.
        let busy = File::options().read(true).write(true).create(true).truncate(false).open(&lock).unwrap();
        busy.try_lock().unwrap();
        assert!(matches!(LockGuard::take_over(&sheet), Err(LockError::Held(_))));
        drop(busy);
        fs::write(&lock, "not json").unwrap();
        assert!(matches!(LockGuard::acquire(&sheet), Err(LockError::Held(_))));
    }

    #[test]
    fn a_lock_left_by_a_crash_is_taken_again() {
        let dir = tempfile::tempdir().unwrap();
        let board = dir.path().join("a.kicad_pcb");
        let lock = LockGuard::path_of(&board);
        let left = |host: &str| json!({ "hostname": host, "username": "sam (Backplane-eCAD)", "app": OURS, "token": "old" }).to_string();
        fs::write(&lock, left(&host())).unwrap();
        drop(LockGuard::acquire(&board).unwrap());
        assert!(!lock.exists());
        // On a shared disk one of another machine may be alive.
        fs::write(&lock, left("elsewhere.invalid")).unwrap();
        assert!(matches!(LockGuard::acquire(&board), Err(LockError::Held(_))));
        // No folder to write in is no reason to refuse the document.
        assert!(matches!(LockGuard::acquire(&dir.path().join("none/a.kicad_pcb")), Err(LockError::Unavailable(_))));
    }

    #[test]
    fn a_document_takes_its_companions_along() {
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("old.kicad_pcb"), dir.path().join("copies/new.v2.kicad_pcb"));
        fs::create_dir(new.parent().unwrap()).unwrap();
        let project = "{\n  \"board\": { \"a\": 1e-05, \"filename\": \"other\" },\n  \"meta\": {\n    \"filename\": \"old.kicad_pro\",\n    \"version\": 3\n  }\n}\n";
        fs::write(&old, "board").unwrap();
        assert_eq!(copy_companions(&old, &new).unwrap(), Vec::<PathBuf>::new());
        for (end, text) in [("old.kicad_pro", project), ("old.kicad_dru", "rules"), ("old.kicad_plan", "plan"), ("old.kicad_pcb.backplane.json", "{}"), ("old.kicad_prl", "window")] {
            fs::write(dir.path().join(end), text).unwrap();
        }
        // One that is there already is somebody's.
        fs::write(new.with_file_name("new.v2.kicad_dru"), "mine").unwrap();
        let made = copy_companions(&old, &new).unwrap();
        assert_eq!(made.len(), 3);
        let folder = new.parent().unwrap();
        assert_eq!(files(folder), ["new.v2.kicad_dru", "new.v2.kicad_pcb.backplane.json", "new.v2.kicad_plan", "new.v2.kicad_pro"]);
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        assert_eq!((read("new.v2.kicad_dru"), read("new.v2.kicad_plan")), ("mine".into(), "plan".into()));
        // It names itself, and every other byte is as it was.
        assert_eq!(read("new.v2.kicad_pro"), project.replace("old.kicad_pro", "new.v2.kicad_pro"));
        // Under its own name, and again, nothing happens.
        assert!(copy_companions(&old, &old).unwrap().is_empty() && copy_companions(&old, &new).unwrap().is_empty());
        assert_eq!(fs::read_to_string(dir.path().join("old.kicad_pro")).unwrap(), project);
        // What could not be copied is told, by name.
        let why = copy_companions(&old, &dir.path().join("none/b.kicad_pcb")).unwrap_err();
        assert!(why.contains("b.kicad_pro") && why.contains("b.kicad_dru"), "{why}");
    }

    #[cfg(unix)]
    #[test]
    fn a_companion_keeps_its_mode_but_can_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (old, new) = (dir.path().join("a.kicad_pcb"), dir.path().join("b.kicad_pcb"));
        for (end, mode) in [("kicad_pro", 0o640), ("kicad_dru", 0o444)] {
            let path = old.with_extension(end);
            fs::write(&path, "x").unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        }
        copy_companions(&old, &new).unwrap();
        let mode = |end| fs::metadata(new.with_extension(end)).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode("kicad_pro"), mode("kicad_dru")), (0o640, 0o644));
    }
}
