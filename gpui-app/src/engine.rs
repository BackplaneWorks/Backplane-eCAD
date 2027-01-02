//! Safe document boundary between the GPUI editor and Blood.

pub(crate) use blood::{BoardSelectOp, FootprintAttr, GroupOp, GroupPropertiesInfo, HorizJustify, PadSettings, Picks, PushPadFilter, SymbolAttr, TableOp, apply_design_block, is_default_variant_name, same_variant_name, select_tools};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerInfo {
    pub id: i32,
    pub name: String,
    /// Packed RRGGBBAA, matching canvas::Item.
    pub color: u32,
    pub copper: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Marker {
    pub at: [f64; 2],
    pub severity: String,
    pub message: String,
    pub ids: Vec<u64>,
    /// The sub-sheet `at` is on, when that is not the open document.
    pub sheet: Option<String>,
}

impl LayerInfo {
    /// The fields of symbols, sheets and labels, which KiCad does not count for where those are.
    pub fn is_field(&self) -> bool {
        matches!(self.name.as_str(), "References" | "Values" | "Fields")
    }
    pub fn new(id: i32, name: String) -> Self {
        let rgb = match name.as_str() {
            "Junctions" => crate::theme::layer_color_u32("Wires"),
            "Global labels" | "Hierarchical labels" => 0xffcc80,
            "Symbol bodies" | "Pins" => 0xff9494,
            "Pin names" | "Values" => 0x70dbda,
            "References" | "Fields" => 0xe5edf4,
            "Pin numbers" | "No connects" => 0xa3bffa,
            _ => crate::theme::layer_color_u32(&name),
        };
        let color = (rgb << 8) | 0xff;
        let copper = name.ends_with(".Cu");
        Self {
            id,
            name,
            color,
            copper,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_uses_canvas_alpha_and_flags_copper() {
        let front = LayerInfo::new(0, "F.Cu".into());
        assert_eq!(front.color >> 8, crate::theme::layer_color_u32("F.Cu"));
        assert_eq!(front.color & 255, 255);
        assert!(front.copper);
        assert!(LayerInfo::new(4, "In1.Cu".into()).copper);
        assert!(!LayerInfo::new(42, "Edge.Cuts".into()).copper);
    }
}

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use crate::{canvas::Review, review_focus::ReviewFocus};

/// Told when an agent holds what the person is changing; the person then takes it over.
const CLAIMED: &str = "item or region claimed by another actor";

fn mm(n: i64) -> f64 {
    n as f64 / 1e6
}

/// A file's size and time, by which a change made elsewhere is noticed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Stamp(
    u64,
    std::time::SystemTime,
    #[cfg(unix)] u64,
    // The file itself: two saves of one size within a tick of the clock differ only in this.
    #[cfg(any(unix, windows))] u64,
);
/// The number of a file, that a file put in its place does not have.
#[cfg(windows)]
fn file_number(path: &Path) -> Option<u64> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES, GetFileInformationByHandle};
    let file = fs::OpenOptions::new().access_mode(FILE_READ_ATTRIBUTES).custom_flags(FILE_FLAG_BACKUP_SEMANTICS).open(path).ok()?;
    let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: the handle is open and `info` is written before it is read.
    (unsafe { GetFileInformationByHandle(file.as_raw_handle() as _, &mut info) } != 0)
        .then_some((info.nFileIndexHigh as u64) << 32 | info.nFileIndexLow as u64)
}
impl Stamp {
    fn from(_path: &Path, meta: &fs::Metadata) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Some(Self(
            meta.len(),
            meta.modified().ok()?,
            #[cfg(unix)]
            meta.dev(),
            #[cfg(unix)]
            meta.ino(),
            #[cfg(windows)]
            file_number(_path).unwrap_or(0),
        ))
    }
    pub(crate) fn of(path: &Path) -> Option<Self> {
        Self::from(path, &fs::metadata(path).ok()?)
    }
    /// Whether the engine means this one: it counts the time in ns. Windows has it in steps of 100 ns.
    fn is(&self, len: u64, ns: i64) -> bool {
        let at = self.1.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as i64);
        self.0 == len && at.abs_diff(ns) < if cfg!(windows) { 1_000_000 } else { 1 }
    }
    /// One that the engine knew, and that no file has now.
    fn past(len: u64, ns: i64) -> Self {
        Self(
            len,
            std::time::UNIX_EPOCH + std::time::Duration::from_nanos(ns.max(0) as u64),
            #[cfg(unix)]
            0,
            #[cfg(any(unix, windows))]
            0,
        )
    }
}

/// The stamp of the file that a save may replace: it still holds what was read or written here at `known`.
fn replaceable(path: &Path, known: Option<Stamp>) -> Result<Stamp, String> {
    let known = known.ok_or("Cannot verify the original file. Use Save As.")?;
    Stamp::of(path).filter(|&now| now == known || contents::same(path, known, now)).ok_or_else(|| format!("Saving {}: {CHANGED}", path.display()))
}

/// What the person chose for a file that someone else wrote while it has unsaved changes here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConflictResolution {
    /// What is here replaces the file, whatever that holds now.
    Overwrite,
    /// The file as it is on the disk. What is unsaved here is lost once the caller takes that document.
    Reload,
    /// What is here goes to another file. This one stays open, unsaved and in conflict.
    SaveCopy(PathBuf),
}
/// What came of it.
pub enum Resolved {
    Saved,
    /// Known to nobody else until it is published, see `Document::publish`.
    Reloaded(Box<Document>),
    Copied(PathBuf),
}

/// An edit that came through the agent server, or the undo of one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub revision: u64,
    pub actor: String,
    pub label: String,
    /// True for either direction of replay, matching kb_changes.
    pub undo: bool,
    pub replay_of: u64,
    pub redo: bool,
    pub redo_cleared: bool,
    pub ids: Vec<u64>,
    pub area: Option<[f64; 4]>,
}

pub(crate) fn persist(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write(path, bytes).map(|_| ())
}

/// Replace an existing settings file only if it still matches the editor's snapshot.
pub(crate) fn replace_unchanged(path: &Path, original: &[u8], next: &[u8]) -> io::Result<()> {
    let stamp = Stamp::of(path).ok_or_else(|| io::Error::other("Cannot verify the project file"))?;
    if fs::read(path)? != original {
        return Err(io::Error::other("Project changed on disk. Reopen the table before saving."));
    }
    write_checked(path, next, Some(stamp)).map(|_| ())
}

/// Commit a complete Blood writer result in the destination directory. Do not
/// truncate a live design on failed writes, or replace a user's symlink.
/// Gives the written file's stamp, taken before anyone else could see the file.
fn write(path: &Path, bytes: &[u8]) -> io::Result<Option<Stamp>> {
    write_checked(path, bytes, None)
}

/// Write a complete file atomically beside `path` and move it into place (never truncates a live
/// file on failed writes).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write(path, bytes).map(|_| ())
}

fn write_checked(path: &Path, bytes: &[u8], expected: Option<Stamp>) -> io::Result<Option<Stamp>> {
    stage(path, bytes)?.place(path, expected)
}

/// What is to become a file, complete on the disk beside it. Dropped, it leaves nothing behind.
struct Staged {
    tmp: PathBuf,
    target: PathBuf,
    stamp: Option<Stamp>,
    /// Of the file there was, and of this one.
    permissions: Option<fs::Permissions>,
}
impl Staged {
    /// Puts it in place of the file, unless that is no longer the expected one.
    fn place(self, path: &Path, expected: Option<Stamp>) -> io::Result<Option<Stamp>> {
        if expected.is_some() && (Stamp::of(path) != expected || Stamp::of(&self.target) != expected) {
            return Err(io::Error::other(CHANGED));
        }
        // Writing can take long. Whoever protected the file meanwhile is not overruled.
        if self.permissions.is_some() && fs::metadata(&self.target).ok().map(|m| m.permissions()) != self.permissions {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "The file's permissions changed meanwhile. Save again."));
        }
        fs::rename(&self.tmp, &self.target)?;
        // A FAT disk numbers files by their place in the folder, so a renamed one has another number.
        #[cfg(windows)]
        if let (Some(ours), Some(now)) = (self.stamp, Stamp::of(&self.target))
            && (ours.0, ours.1) == (now.0, now.1)
        {
            return Ok(Some(now));
        }
        Ok(self.stamp)
    }
}
impl Drop for Staged {
    fn drop(&mut self) {
        // Gone already when it was put in place.
        let _ = fs::remove_file(&self.tmp);
    }
}
const CHANGED: &str = "The file changed on disk. Choose in the bar over the drawing what to keep: a copy of yours, the file on disk, or yours in its place.";

/// The slow part of a save. It waits for the disk.
fn stage(path: &Path, bytes: &[u8]) -> io::Result<Staged> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    if bytes.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "empty writer output",
        ));
    }
    let (target, permissions) = match fs::metadata(path) {
        Ok(meta) if meta.is_file() && !meta.permissions().readonly() => {
            (agents::canonical_path(path)?, Some(meta.permissions()))
        }
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "destination is not a writable file",
            ));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            (path.to_owned(), None)
        }
        Err(e) => return Err(e),
    };
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let (tmp, mut file) = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let tmp = target.with_file_name(format!(".blood-{}-{n}.tmp", std::process::id()));
        if tmp == target {
            continue;
        }
        match options.open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        file.write_all(bytes)?;
        if let Some(mode) = permissions.clone() {
            file.set_permissions(mode)?;
        }
        file.sync_all()?;
        drop(file);
        // Windows finalizes the modification time at close.
        Ok(Stamp::from(&tmp, &fs::metadata(&tmp)?))
    })();
    match result {
        Ok(stamp) => Ok(Staged { tmp, target, stamp, permissions }),
        Err(e) => {
            let _ = fs::remove_file(tmp);
            Err(e)
        }
    }
}

#[test]
fn guarded_save_preserves_external_replacements_and_deletions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("original.data");
    persist(&path, b"initial").unwrap();
    let stamp = Stamp::of(&path).unwrap();
    let saved = write_checked(&path, b"updated", Some(stamp)).unwrap().unwrap();
    assert_eq!(Stamp::of(&path), Some(saved));
    persist(&path, b"external").unwrap();
    let error = write_checked(&path, b"pending", Some(saved)).unwrap_err();
    assert!(error.to_string().contains("changed on disk"));
    assert_eq!(fs::read(&path).unwrap(), b"external");
    fs::remove_file(&path).unwrap();
    assert!(write_checked(&path, b"pending", Some(saved)).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn a_file_written_again_as_it_was_is_no_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.kicad_pcb");
    persist(&path, b"(kicad_pcb one)").unwrap();
    let known = Stamp::of(&path).unwrap();
    contents::read(&path, Some(known));
    let later = |s| known.1 + std::time::Duration::from_secs(s);
    // Touched: the same file with another time.
    fs::File::options().write(true).open(&path).unwrap().set_modified(later(5)).unwrap();
    let touched = Stamp::of(&path).unwrap();
    assert!(touched != known);
    assert_eq!(replaceable(&path, Some(known)), Ok(touched));
    assert_eq!(contents::same_soon(&path, known, touched), Some(true));
    // Another branch and back, as git does it: gone, then another file with the same in it.
    fs::remove_file(&path).unwrap();
    assert!(replaceable(&path, Some(known)).is_err());
    fs::write(&path, "(kicad_pcb two)").unwrap();
    assert!(replaceable(&path, Some(known)).is_err());
    fs::remove_file(&path).unwrap();
    fs::write(&path, "(kicad_pcb one)").unwrap();
    let back = replaceable(&path, Some(known)).unwrap();
    assert_eq!(Some(back), Stamp::of(&path));
    // And the save replaces it.
    write_checked(&path, b"(kicad_pcb mine)", Some(back)).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"(kicad_pcb mine)");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn what_someone_else_wrote_is_a_conflict_until_it_is_forced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.kicad_sch");
    persist(&path, b"(kicad_sch one)").unwrap();
    let known = Stamp::of(&path).unwrap();
    contents::read(&path, Some(known));
    // As long as it was, which only its bytes tell.
    persist(&path, b"(kicad_sch two)").unwrap();
    let now = Stamp::of(&path).unwrap();
    assert!(!contents::same(&path, known, now));
    let why = replaceable(&path, Some(known)).unwrap_err();
    assert!(why.contains("changed on disk") && why.contains("a copy of yours"), "{why}");
    assert!(write_checked(&path, b"mine", Some(known)).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"(kicad_sch two)");
    // Nobody knows what it held: then a new stamp is a change, also with the same bytes.
    let unknown = Stamp::past(15, 1);
    assert!(replaceable(&path, Some(unknown)).is_err() && replaceable(&path, None).is_err());
    // Forced, it is replaced whole and nothing is left beside it, and where it was gone it is there again.
    let forced = write_checked(&path, b"mine", None).unwrap();
    contents::wrote(forced, b"mine");
    assert_eq!((fs::read(&path).unwrap(), replaceable(&path, forced).ok()), (b"mine".to_vec(), forced));
    fs::remove_file(&path).unwrap();
    write_checked(&path, b"mine again", None).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"mine again");
    assert!(write_checked(&path, b"", None).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"mine again");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn a_large_file_is_compared_without_waiting_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.kicad_pcb");
    let text = vec![b'x'; 5 << 20];
    fs::write(&path, &text).unwrap();
    let known = Stamp::of(&path).unwrap();
    contents::read(&path, Some(known));
    fs::remove_file(&path).unwrap();
    fs::write(&path, &text).unwrap();
    fs::File::options().write(true).open(&path).unwrap().set_modified(known.1 + std::time::Duration::from_secs(9)).unwrap();
    let now = Stamp::of(&path).unwrap();
    for _ in 0..1000 {
        if contents::same_soon(&path, known, now) == Some(true) { return }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("it was never read");
}

/// The same with an open document: saved, in the background too, over a file that holds what it held, refused over
/// another one, and forced on the person's word.
#[test]
#[ignore = "requires the real Blood library"]
fn a_document_in_conflict_can_be_resolved() {
    const BOARD: &str = "(kicad_pcb (version 20241229) (generator \"pcbnew\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal))\n\t(gr_text \"A\" (at 10 10) (layer \"F.Cu\") (uuid \"11111111-1111-4111-8111-111111111111\") (effects (font (size 1 1) (thickness 0.1)))))\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.kicad_pcb");
    fs::write(&path, BOARD).unwrap();
    let mut doc = Document::open_shared(&path).unwrap();
    let id = doc.find("11111111-1111-4111-8111-111111111111").unwrap();
    let edit = |doc: &mut Document| doc.apply(&Edit::Move { ids: vec![id], delta: [1., 0.] }).unwrap();
    let again = |path: &Path, text: &[u8]| {
        fs::remove_file(path).unwrap();
        fs::write(path, text).unwrap();
        fs::File::options().write(true).open(path).unwrap().set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60)).unwrap();
    };
    edit(&mut doc);
    again(&path, BOARD.as_bytes());
    assert!(!doc.written_elsewhere() && doc.outside().is_none() && doc.unsaved_now());
    doc.save().unwrap();
    // In the background, with the file written again before and during it.
    edit(&mut doc);
    let saved = fs::read(&path).unwrap();
    again(&path, &saved);
    let mut saving = doc.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    again(&path, &saved);
    doc.finish_save(saving).unwrap();
    assert!(!doc.unsaved_now() && fs::read_to_string(&path).unwrap() == doc.text().unwrap());

    // A real change is refused until the person chooses.
    edit(&mut doc);
    let theirs = format!("{BOARD}\n");
    fs::write(&path, &theirs).unwrap();
    assert!(doc.outside().is_some() && doc.save().is_err() && doc.begin_save().is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), theirs);
    let copy = dir.path().join("copy.kicad_pcb");
    assert!(matches!(doc.resolve_conflict(ConflictResolution::SaveCopy(copy.clone())), Ok(Resolved::Copied(_))));
    assert!(copy.is_file() && doc.unsaved_now() && doc.written_elsewhere());
    let Ok(Resolved::Reloaded(mut file)) = doc.resolve_conflict(ConflictResolution::Reload) else { panic!("not read") };
    assert!(!file.same_as(&doc) && !file.dirty() && doc.unsaved_now());
    drop(file);
    assert!(matches!(doc.resolve_conflict(ConflictResolution::Overwrite), Ok(Resolved::Saved)));
    assert!(!doc.unsaved_now() && !doc.written_elsewhere() && fs::read_to_string(&path).unwrap() == doc.text().unwrap());
    // Gone: no save until it is forced.
    edit(&mut doc);
    fs::remove_file(&path).unwrap();
    assert!(doc.save().is_err() && !path.exists());
    doc.save_force().unwrap();
    assert!(path.is_file() && !doc.unsaved_now());
}

#[cfg(unix)]
#[test]
fn a_file_protected_while_it_is_written_is_kept() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.data");
    fs::write(&path, "old").unwrap();
    let mode = |mode| fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o600);
    let stamp = Stamp::of(&path);
    for expected in [stamp, None] {
        mode(0o600);
        let staged = stage(&path, b"new").unwrap();
        mode(0o400);
        assert!(staged.place(&path, expected).unwrap_err().to_string().contains("permissions"));
        assert!(stage(&path, b"new").is_err());
        assert_eq!((fs::read(&path).unwrap(), fs::metadata(&path).unwrap().permissions().mode() & 0o777), (b"old".to_vec(), 0o400));
    }
    mode(0o640);
    stage(&path, b"new").unwrap().place(&path, stamp).unwrap();
    assert_eq!((fs::read(&path).unwrap(), fs::metadata(&path).unwrap().permissions().mode() & 0o777), (b"new".to_vec(), 0o640));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn writer_preserves_existing_bytes_on_invalid_output() {
    let dir = std::env::temp_dir().join(format!("blood-save-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("test.data");
    persist(&path, b"first\r\n").unwrap();
    assert!(persist(&path, b"").is_err());
    assert_eq!(fs::read(&path).unwrap(), b"first\r\n");
    persist(&path, b"second\r\n").unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"second\r\n");
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

use crate::{
    canvas::{Item, Scene, XY},
    editors::pair::{PairLead, PairLeg, PairSizes, PairStart, Two},
    editors::tools::{Edit, Lead, Start, Way},
    editors::tune::{TuneSpec, Tuned},
};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

pub use blood::preview;
/// A request to Blood that needs no open document. It can run on a background worker.
pub(crate) fn ask(name: &str, input: &serde_json::Value) -> Result<serde_json::Value, String> {
    blood::dispatch(name, input)
}
pub(crate) use blood::pictures::LibraryPictures;
use serde_json::Value;
use crate::editors::track_corners::Bend;
use crate::editors::via_stacks::Stack;

type Properties = Vec<(String, String, bool)>;

/// A document is opened by the background executor and moved to the pane.
/// Mutations require a unique borrow. Each actor has its own undo stack.
pub struct Document {
    path: PathBuf,
    /// What all of its views have in common.
    place: Arc<Common>,
    engine: Box<dyn Session + Send>,
    saved: SavePoint,
    /// The save that `saved` counts from.
    based: u64,
    /// The file as it was before it was read, or as it was written here.
    stamp: Option<Stamp>,
    /// What agents did through their server, and who lost a claim to the person, not yet told.
    news: Vec<Change>,
    displaced: Vec<String>,
    /// What the person has to know about the file that was opened, not yet told.
    notice: Option<String>,
    /// The person's own steps that can be undone and redone.
    steps: steps::Steps,
    /// Why some of what was to be worked out again stays as it was, not yet told.
    kept: Vec<String>,
    /// What is still being made, and what became of what was.
    pending: Option<deferred::Pending>,
    landed: Option<deferred::Landed>,
    #[cfg(test)]
    waits: usize,
}

/// A file being written while its document is worked on. Dropped unfinished, the file stays as it was.
pub struct Saving {
    doc: u64,
    path: PathBuf,
    text: String,
    /// The file it takes the place of, as it was known here when it was begun.
    known: Option<Stamp>,
    revision: u64,
    /// The revision on disk when it was begun. Another one means a later save, or another document in its place,
    /// whose revisions start anew.
    based: Option<u64>,
    staged: Option<Staged>,
}
impl Saving {
    /// Whether it is a save of this open document.
    pub fn is_of(&self, doc: &Document) -> bool {
        self.doc == doc.engine.handle()
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    /// Waits for the disk; never on the UI thread.
    pub fn write(&mut self) -> Result<(), String> {
        let text = std::mem::take(&mut self.text);
        let staged = stage(&self.path, text.as_bytes()).map_err(|e| format!("Saving {}: {e}", self.path.display()))?;
        contents::wrote(staged.stamp, text.as_bytes());
        self.staged = Some(staged);
        Ok(())
    }
}

/// What the views of one open document have in common.
struct Common {
    structure: Mutex<Option<structure_file::Construction>>,
    path: Mutex<PathBuf>,
    /// Has or had several views. One that is left may not have read the last changes of the others yet.
    shared: AtomicBool,
    /// The revisions it was opened at and last saved at.
    opened: u64,
    saved: AtomicU64,
    /// The file of someone else that the person keeps this document over. While that is what is on
    /// disk, the document is unsaved, also when nothing in it was changed.
    kept_over: Mutex<Option<Stamp>>,
    /// The person was told that the file is gone: the next save writes it anew.
    gone: AtomicBool,
}
/// What can give another view of an open document, for as long as it is open.
trait Origin: Send + Sync {
    fn view(self: Arc<Self>) -> Result<Box<dyn Session + Send>, String>;
    fn text(&self) -> Result<Vec<u8>, String>;
    fn unsaved(&self) -> Result<bool, String>;
    fn handle(&self) -> u64;
    fn revision(&self) -> Result<u64, String>;
    /// An engine request about it as it stands.
    fn ask(&self, op: &str, input: &Value) -> Result<Value, String>;
}
struct Opened {
    place: Arc<Common>,
    origin: std::sync::Weak<dyn Origin>,
    steps: steps::Steps,
    stamp: Option<Stamp>,
}
/// What `open_shared` opened, the latest last.
static OPENED: Mutex<Vec<Opened>> = Mutex::new(vec![]);

// A group's revision changes every time it crosses stacks. Toggling its
// identity tracks differences from disk even when a dependent edit is
// taken back out of order and a newer edit by the same actor survives.
#[derive(Clone)]
struct SavePoint {
    observed: u64,
    changed: std::collections::HashSet<u64>,
    unreachable: bool,
}

#[derive(Clone, Copy)]
enum Step {
    Edit,
    Undo,
    Redo,
}

impl SavePoint {
    fn at(observed: u64) -> Self {
        Self { observed, changed: Default::default(), unreachable: false }
    }

    fn record(&mut self, revision: u64, replay_of: u64) {
        if self.observed.checked_add(1) != Some(revision) {
            self.unreachable = true;
        }
        self.observed = revision;
        if replay_of == 0 || !self.changed.remove(&replay_of) {
            self.changed.insert(revision);
        }
    }

    fn dirty(&self, revision: u64) -> bool {
        self.unreachable || self.observed != revision || !self.changed.is_empty()
    }
}

#[cfg(unix)]
#[test]
fn a_file_written_again_at_once_is_another_one() {
    let file = tempfile::NamedTempFile::new().unwrap();
    let at = std::time::UNIX_EPOCH + std::time::Duration::new(1_798_000_000, 800_000);
    let write = |text: &str, at| {
        fs::write(file.path(), text).unwrap();
        file.as_file().set_modified(at).unwrap();
        Stamp::of(file.path()).unwrap()
    };
    let a = write("A", at);
    let ns = 1_798_000_000_000_800_000;
    assert!(a.is(1, ns) && Stamp::past(1, ns).is(1, ns) && Stamp::past(1, ns) != a);
    // As long, and half a millisecond later.
    assert!(!write("B", at + std::time::Duration::from_micros(500)).is(1, ns));
}

#[test]
fn save_point_tracks_independent_branches() {
    let mut saved = SavePoint::at(8);
    saved.record(9, 7); // Undo an edit already on disk.
    saved.record(10, 0);
    assert!(saved.dirty(10));
    saved.record(11, 9);
    assert!(saved.dirty(11));
    saved.record(12, 10);
    assert!(!saved.dirty(12));
    saved.record(13, 0);
    saved.record(14, 8); // A saved group, not the new edit.
    assert!(saved.dirty(14));
    saved.record(15, 13);
    assert!(saved.dirty(15));
    saved.record(16, 14);
    assert!(!saved.dirty(16));
    let mut missed = SavePoint::at(0);
    missed.record(2, 0);
    missed.record(3, 2);
    assert!(missed.dirty(3));
}

/// Blood reserves the empty actor for the local person. Never let an absent
/// or malformed IPC identity silently use the person's undo stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Actor<'a> {
    Person,
    Agent(&'a str),
}

impl<'a> Actor<'a> {
    fn agent(id: &'a str) -> Result<Self, String> {
        if id.trim().is_empty() || id != id.trim() || id.chars().any(char::is_control) {
            Err("Expected a nonempty agent identity without surrounding whitespace or control characters".into())
        } else {
            Ok(Self::Agent(id))
        }
    }
    fn from_optional(id: Option<&'a str>) -> Result<Self, String> {
        id.map_or(Ok(Self::Person), Self::agent)
    }
    fn blood_id(self) -> &'a str {
        match self {
            Self::Person => "",
            Self::Agent(id) => id,
        }
    }
}

/// An item as its file has it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filed {
    /// "segment", "global_label", …, "line" for a sheet's polyline of two points, and the type of a dimension.
    pub key: String,
    pub sort: String,
    /// Its layers as written, "*.Cu" among them. None on a sheet.
    pub layers: Vec<String>,
    /// Where KiCad says it is: the origin of a part, the start of a line, the centre of an arc.
    pub at: XY,
}

trait Session {
    fn route_start(&mut self, path: &Path, at: XY, grid: Option<XY>, layer: &str, reach: blood::Joining) -> Result<Start, String>;
    fn hold_track(&mut self, ids: &[u64], at: XY, free: bool, alone: bool) -> Result<Option<Held>, String>;
    fn grab_point(&mut self, ids: &[u64], at: XY, grid: XY) -> Result<XY, String>;
    fn hold_block(&mut self, ids: &[u64], at: XY, free: bool) -> Result<Option<Held>, String>;
    fn drag_lead(&mut self, held: &Held, to: XY, way: Way) -> Result<Dragged, String>;
    fn spread_lead(&mut self, root: u64, tracks: &[u64], from: XY, to: XY, distance: f64) -> Result<Dragged, String>;
    #[allow(clippy::too_many_arguments)]
    fn route_lead(
        &mut self, net: &str, layer: &str, sizes: blood::Sizes, from: XY, to: XY, raw: XY, bend: Bend, way: Way, reach: blood::Joining,
    ) -> Result<Lead, String>;
    fn tune_start(&mut self, path: &Path, at: XY, layer: &str, reach: f64, spec: &TuneSpec) -> Result<Option<Tuned>, String>;
    fn tune_lead(&mut self, start: &Tuned, pattern: &crate::editors::sexpr::Sexpr) -> Result<Tuned, String>;
    fn tuning_at(&mut self, ids: &[u64]) -> Result<Option<crate::editors::tune::Placed>, String>;
    fn tuning_box(&self, ids: &[u64]) -> Result<Option<crate::editors::tune::TuningBox>, String>;
    /// What became of the tracks that were last optimized.
    fn optimized(&self) -> blood::OptimizedTracks;
    fn recut_lead(&mut self, ids: &[u64], at: XY, how: crate::editors::recut::Recut, unseen: u16) -> Result<Option<crate::editors::recut::Lead>, String>;
    fn pair_start(&mut self, path: &Path, at: XY, grid: Option<XY>, layer: &str, reach: blood::Joining) -> Result<PairStart, String>;
    #[allow(clippy::too_many_arguments)]
    fn pair_lead(
        &mut self, nets: &Two<String>, leg: &PairLeg, sizes: PairSizes, to: XY, raw: XY, straight: bool, way: Way, reach: blood::Joining, vias: Option<&crate::editors::tools::Span>,
    ) -> Result<PairLead, String>;
    fn layer_span(&mut self, _from: &str, _next: &str, _at: XY, _mode: crate::editors::tools::ViaSpans, _sizes: [(f64, f64); 2], _presets: Vec<crate::editors::via_stacks::Stack>) -> Result<Option<crate::editors::tools::Span>, String> {
        Ok(None)
    }
    fn check_layer_change(&mut self, from: &str, next: &str, pair: Option<&[String; 2]>, span: Option<&crate::editors::tools::Span>, at: XY, anchor: Option<RouteTarget>) -> Result<String, String>;
    fn sizes_on(&mut self, net: &str, mate: Option<&str>, layer: &str, at: XY) -> Result<Option<Ruled>, String>;
    fn via_sizes(&mut self, net: &str, layer: &str, at: XY, span: &crate::editors::tools::Span) -> Result<Option<[f64; 2]>, String>;
    fn via_fits(&mut self, net: &str, at: XY, sizes: blood::Sizes) -> Result<bool, String>;
    fn span_fits(&mut self, net: &str, at: XY, span: &crate::editors::tools::Span) -> Result<bool, String>;
    fn via_pushes(&mut self, net: &str, at: XY, sizes: blood::Sizes, span: Option<&crate::editors::tools::Span>) -> Result<bool, String>;
    fn start_fill(&mut self) -> Result<Fill, String>;
    fn install_fill(&mut self, actor: &str, filled: &Filled) -> Result<Vec<u64>, String>;
    fn find(&mut self, address: &str) -> Result<u64, String>;
    fn child(&mut self, address: &str) -> Result<Child, String>;
    fn placed(&self, _ids: &[String]) -> (Vec<u64>, Vec<Child>) {
        Default::default()
    }
    fn with_number(&self, part: u64, number: &str) -> Result<Vec<u64>, String>;
    fn review(&mut self, focus: &ReviewFocus) -> Result<Review, String>;
    fn uuid(&self, id: u64) -> Result<String, String>;
    fn has_uuid(&self, id: u64) -> bool;
    fn filed(&self, id: u64) -> Result<Filed, String>;
    fn ghost(&mut self, edits: &[Edit]) -> Result<Vec<Item>, String>;
    fn special_clip(&mut self, clip: &str, how: References, no_nets: bool) -> Result<String, String>;
    fn unseen(&mut self, pins: bool, icons: bool, fields: bool) -> Result<Vec<Item>, String>;
    fn pin_icons(&self) -> Result<Vec<Item>, String>;
    fn unit_of(&self, id: u64) -> Result<Unit, String>;
    fn sheet_choices(&self, id: u64, key: &str, now: &str) -> Vec<String>;
    fn field_templates(&self) -> Vec<(String, bool)>;
    fn swappable(&mut self) -> Result<std::sync::Arc<Vec<Swappable>>, String>;
    fn sheet_pin_spots(&mut self) -> Result<Vec<(u64, PinSpot)>, String>;
    fn in_place_of_pins(&self, ids: &[u64]) -> Result<Vec<u64>, String>;
    fn owner(&self, id: u64) -> Result<u64, String>;
    fn reference_of(&mut self, id: u64) -> Result<Option<String>, String>;
    fn part_lines(&mut self, scene: &Scene) -> Result<Vec<PartLine>, String>;
    /// Whether these are on the back, for those that are parts.
    fn part_sides(&self, ids: &[u64]) -> HashMap<u64, Option<bool>>;
    fn word_of(&self, id: u64) -> Result<&'static str, String>;
    fn table_cells_for_uuids(&self, uuids: &std::collections::HashSet<String>) -> Vec<u64>;
    fn table_cell_grid_pos(&self, id: u64) -> Option<(u64, usize, usize)>;
    fn table_cell_range(&self, a: u64, b: u64) -> Option<Vec<u64>>;
    fn paste_into_table_cells(&mut self, actor: &str, cell_ids: &[u64], clip_text: &str) -> Result<bool, String>;
    fn pin_name(&self, id: u64) -> Result<String, String>;
    fn free_ends(&mut self) -> Result<Vec<LooseEnd>, String>;
    fn mirrorable(&self, ids: &[u64], slanted: bool) -> Result<(Vec<u64>, Skipped), String>;
    fn out_of_sheet(&self, at: XY) -> Result<Option<f64>, String>;
    fn unit_labels(&mut self, ids: &[u64]) -> Result<Vec<Vec<u64>>, String>;
    fn bus_nets(&mut self, id: u64, near: XY) -> Result<(XY, Vec<String>), String>;
    fn class_net(&mut self, id: u64) -> Result<Option<String>, String>;
    fn bus_alias_item(&mut self, id: u64) -> Result<Option<BusAliasItem>, String>;
    fn sch_highlight_target(&mut self, id: u64) -> Result<Option<SchHighlightTarget>, String>;
    fn sch_highlight_nets_for(&mut self, conn: &str, bus_members: bool) -> Result<Vec<String>, String>;
    fn nets_of_pins(&mut self) -> Result<(String, crate::editors::schematic_review::PinNets), String>;
    fn all_nets(&mut self) -> Result<Vec<String>, String>;
    fn claim(
        &mut self,
        actor: Actor<'_>,
        ids: &[u64],
        areas: &[[f64; 4]],
        ttl_ms: u64,
    ) -> Result<u64, String>;
    fn heartbeat(&mut self, actor: &str, token: u64, ttl_ms: u64) -> Result<(), String>;
    fn release(&mut self, actor: &str, token: u64) -> Result<(), String>;
    fn changes(&mut self, since: u64, limit: u32) -> Result<Value, String>;
    fn conflict(&mut self, actor: &str) -> Result<Value, String>;
    fn notices(&mut self, actor: &str, clear: bool) -> Result<Value, String>;
    fn hold(&mut self, id: u64, on: bool) -> Result<(), String>;

    fn handle(&self) -> u64;
    /// The document's revision now, which may be past the one read here.
    fn current(&mut self) -> Result<u64, String>;
    /// Whether it is unsaved by Blood's count. Slow when the document has changed since it was read.
    fn unsaved(&self) -> Result<bool, String>;
    /// The same while this is at the document's revision (the caller has looked), without asking Blood again until
    /// the revision here or the one on disk is another.
    fn unsaved_known(&self) -> Result<bool, String> { self.unsaved() }
    fn since(&mut self, revision: u64) -> Result<Vec<Change>, String>;
    /// What changed since a revision that was read here, by what was read.
    fn delta(&self, since: u64) -> Option<std::sync::Arc<blood::delta::Delta>>;
    fn refresh(&mut self) -> Result<(), String>;
    fn show_copy(&mut self, project: &str, path: &str) -> Result<bool, String>;
    fn shown_project_dir(&self) -> Option<&Path> {
        None
    }
    fn shown_copy(&self) -> Option<(String, String)> {
        None
    }
    fn item_nets(&mut self) -> Result<Vec<(String, String)>, String> {
        Err("Only a schematic has these".into())
    }
    fn remote_keys(&self) -> BTreeSet<String>;
    fn show_remote(&mut self, fields: HashMap<String, String>) -> Result<bool, String>;
    fn show_place(&mut self, place: Place) -> Result<bool, String>;
    fn sheets_mark(&self) -> u64;
    fn symbol_and_wire_counts(&self) -> (usize, usize) {
        (0, 0)
    }
    fn reread_project(&mut self) -> Result<(), String>;
    fn show_classes(&mut self) -> Result<bool, String> {
        Ok(false)
    }
    fn classes_stale(&self) -> bool {
        false
    }
    fn take_redrawn(&mut self) -> bool {
        false
    }
    /// What the names of its nets are to be looked up for. `None` when they are known, and on a board.
    fn nets_wanted(&self) -> Option<NetsKey> {
        None
    }
    fn nets_reader(&self) -> NetsReader;
    /// False when it was read for another view, or for how this one was before.
    fn install_nets(&mut self, reader: &mut NetsReader) -> bool;
    /// Another view of the same document, read as it is now.
    fn origin(&self) -> std::sync::Weak<dyn Origin>;
    /// How many views there are of it.
    fn views(&self) -> usize;
    /// This view no longer counts as one.
    fn give_up(&mut self);
    fn reader(&self) -> Reader;
    /// `None` when something else was read since `reader`.
    /// A second one to work with on another thread while this stays as it is. It goes before this does.
    fn twin(&mut self) -> Box<dyn Session + Send>;
    /// All that was read and done since, for the one this is a twin of. Nothing is left here.
    fn read_since(&mut self, base: u64) -> Result<Reader, String>;
    /// Whether all of these are there, on a board, and none is locked.
    fn movable(&self, ids: &[u64]) -> bool;
    /// Whether nothing generated is known on the board. Asks nobody.
    fn no_stacks(&self) -> bool;
    fn install(&mut self, reader: Reader) -> Option<(Vec<Change>, bool)>;
    /// End the claim that refused the person. Gives its holder.
    fn take_over(&mut self) -> Result<String, String>;
    fn mark_saved(&mut self) -> Result<(), String>;
    /// The file is as the document was at this revision.
    fn mark_saved_at(&mut self, _revision: u64) -> Result<(), String> { Err("Not supported".into()) }
    /// The revision that is on disk, whoever saved it. `None` from an engine that cannot tell.
    fn saved_revision(&self) -> Result<Option<u64>, String> { Ok(None) }
    /// Whether a document can be edited while its file is written.
    fn saves_behind(&self) -> bool { false }
    fn zone_read(&mut self, op: &str, input: &Value) -> Result<String, String>;
    fn commit_zones(
        &mut self,
        actor: &str,
        base_seq: u64,
        replacements: &[Value],
    ) -> Result<(), String>;
    fn plan_update(&mut self, parts: &crate::editors::sexpr::Sexpr, sheets: blood::Sheets, options: UpdateOptions) -> Result<BoardUpdate, String>;
    fn footprint_shelf(&mut self, ids: &[u64], to: Option<&str>) -> Result<Shelf, String>;
    fn commit_update(&mut self, actor: &str, update: BoardUpdate) -> Result<Vec<u64>, String>;
    /// Write these items over the ones with the same uuids, in one step.
    fn section(&self, name: &str) -> Result<crate::editors::sexpr::Sexpr, String>;
    /// The version at the head of a board.
    fn board_version(&self) -> Result<i64, String> {
        Err("This is no board".into())
    }
    fn put_sections(&mut self, actor: &str, label: &str, sections: &[crate::editors::sexpr::Sexpr]) -> Result<(), String>;
    fn put_items(&mut self, actor: &str, label: &str, items: Vec<crate::editors::sexpr::Sexpr>, spare: &[String]) -> Result<(), String>;
    /// Footprints that say their place in a way the board's format does not have get it as that has it.
    /// Says what the person has to look at.
    fn mend_places(&mut self, _actor: &str, _path: &Path) -> Result<Option<String>, String> {
        Ok(None)
    }
    /// Footprints that KiCad turns wrong or cannot open, as an earlier version wrote them, are put right. Says what was wrong,
    /// and whether that gave nets their numbers.
    fn mend_parts(&mut self, _actor: &str) -> Result<Option<(String, bool)>, String> {
        Ok(None)
    }
    /// Nets that a board with numbered nets has by name get their number. Whether there were any.
    fn mend_nets(&mut self, _actor: &str, _path: &Path) -> Result<bool, String> {
        Ok(false)
    }
    /// Lines that are too long for the KiCad that the file is for are broken up. Whether there were any.
    fn mend_lines(&mut self, _actor: &str, _path: &Path) -> Result<bool, String> {
        Ok(false)
    }
    /// Tables with an id of their own in a format that has none are written anew. Whether there were any.
    fn mend_tables(&mut self, _actor: &str, _path: &Path) -> Result<bool, String> {
        Ok(false)
    }
    /// A file that an earlier version wrote in words that its own KiCad does not read was read in the right ones. Says which KiCad, and what was left out.
    fn mend_words(&mut self, _actor: &str) -> Result<Option<(u32, Option<String>)>, String> {
        Ok(None)
    }
    fn write_charts(&mut self, _actor: &str) -> Result<(), String> {
        Ok(())
    }
    fn new_drawing(&self, _kind: &str, _layer: &str) -> Result<(String, String), String> {
        Err("Only a board has these".into())
    }
    fn has_redo(&self) -> bool;
    fn revision(&self) -> u64;
    fn render(&mut self) -> Result<Vec<u8>, String>;
    fn scene(&mut self) -> Result<Scene, String>;
    fn hit(&mut self, at: XY, tolerance_mm: f64) -> Result<Option<u64>, String>;
    fn hit_seen(&mut self, at: XY, tolerance_mm: f64, scene: &Scene) -> Result<Option<u64>, String>;
    fn hits_seen(&mut self, at: XY, tolerance_mm: f64, scene: &Scene) -> Result<Vec<u64>, String>;
    /// Apply KiCad 17.4's post-filter oversized-footprint penalty, silkscreen-layer preference,
    /// 1.5× adjacent-score cutoff, and active-layer preference (`pcb_selection_tool.cpp:4714-5165`)
    /// to already-filtered board hit candidates.
    fn prefer_active_layer_hits(
        &mut self,
        filtered: &[u64],
        _at: XY,
        _tolerance_mm: f64,
        _view_mm: Option<XY>,
        _scene: &Scene,
    ) -> Result<Vec<u64>, String> {
        Ok(filtered.to_vec())
    }
    fn unrouted(&mut self) -> Result<Vec<Unrouted>, String>;
    fn net_rows(&mut self, path: &Path) -> Result<Vec<NetRow>, String>;
    fn loose(&mut self, ids: &[u64]) -> Result<Vec<Loose>, String>;
    fn targets(&mut self, net: &str, from: XY, layer: Option<&str>) -> Result<Vec<RouteTarget>, String>;
    fn connects(&mut self, at: XY) -> Result<bool, String>;
    fn kind(&mut self, id: u64) -> Result<(String, bool), String>;
    fn nets(&mut self) -> Result<Vec<(String, usize)>, String>;
    fn net_items(&mut self, name: &str) -> Result<Vec<u64>, String>;
    fn pads_of(&mut self, parts: &BTreeSet<String>) -> Result<HashMap<(String, String), Vec<XY>>, String>;
    fn apply(&mut self, actor: &str, edit: &Edit) -> Result<Vec<u64>, String>;
    /// The items as text for the clipboard, held by `from`.
    fn copy_out(&mut self, ids: &[u64], from: XY) -> Result<String, String>;
    /// What the items say, in plain words.
    fn said(&mut self, ids: &[u64]) -> Result<String, String>;
    fn group_member_at(&self, at: XY, tolerance: f64, scene: &Scene) -> Result<Option<u64>, String>;
    fn parent_group(&self, ids: &[u64], expand: bool) -> Result<Option<(u64, Vec<u64>)>, String>;
    fn direct_parent_group(&self, _id: u64) -> Option<u64> {
        None
    }
    fn child_group_in(&self, _id: u64, _entered: Option<u64>) -> Option<u64> {
        None
    }
    fn is_group_ancestor(&self, _ancestor: u64, _descendant: u64) -> bool {
        false
    }
    fn is_group(&self, _id: u64) -> bool {
        false
    }
    fn group_leaves(&self, _ids: &[u64]) -> Vec<u64> {
        vec![]
    }
    fn promote_in_group(&self, ids: &[u64], _entered: Option<u64>) -> Vec<u64> {
        ids.to_vec()
    }
    fn promote_contained_in_group(
        &self,
        ids: &[u64],
        _entered: Option<u64>,
        _group_fits: &dyn Fn(u64, &[(u64, usize)]) -> bool,
    ) -> Vec<u64> {
        ids.to_vec()
    }
    fn enter_group_target(&self, _ids: &[u64], _entered: Option<u64>) -> Option<u64> {
        None
    }
    fn group_op(&mut self, _actor: &str, _op: &GroupOp) -> Result<Vec<u64>, String> {
        Err("Group operations are not supported by this engine".into())
    }
    fn selection_uuids(&self, _ids: &[u64], _entered: Option<u64>) -> Result<Vec<String>, String> {
        Err("Selection UUID lookup is not supported by this engine".into())
    }
    fn inspect_group_properties(&self, _ids: &[u64], _entered: Option<u64>) -> Result<GroupPropertiesInfo, String> {
        Err("Group properties are not supported by this engine".into())
    }
    fn edit_group_properties(
        &mut self,
        _actor: &str,
        _target_uuid: &str,
        _name: &str,
        _locked: Option<bool>,
        _lib_id: &str,
        _keep_members: Option<&[String]>,
    ) -> Result<Vec<u64>, String> {
        Err("Group properties are not supported by this engine".into())
    }
    fn toggle_footprint_attr(
        &mut self,
        _actor: &str,
        _ids: &[u64],
        _flag: FootprintAttr,
        _active_variant: Option<&str>,
    ) -> Result<bool, String> {
        Err("Footprint attribute toggle is not supported by this engine".into())
    }
    fn cycle_body_style(&mut self, _actor: &str, _id: u64) -> Result<Option<u32>, String> {
        Err("Cycle body style is not supported by this engine".into())
    }
    fn clear_variant_symbol(
        &mut self,
        _actor: &str,
        _id: u64,
        _sheet_path: Option<&str>,
        _active_variant: &str,
    ) -> Result<bool, String> {
        Err("Clear variant symbol is not supported by this engine".into())
    }
    fn remove_constraints(
        &mut self,
        _actor: &str,
        _ids: &[u64],
        _entered_group: Option<u64>,
    ) -> Result<usize, String> {
        Err("Remove geometric constraints is not supported by this engine".into())
    }
    fn remove_constraint_uuids(&mut self, _actor: &str, _uuids: &[String]) -> Result<usize, String> {
        Err("Remove geometric constraints is not supported by this engine".into())
    }
    fn is_power_symbol(&mut self, _id: u64) -> Result<bool, String> {
        Ok(false)
    }
    fn toggle_symbol_attr(
        &mut self,
        _actor: &str,
        _ids: &[u64],
        _attr: SymbolAttr,
        _sheet_path: Option<&str>,
        _active_variant: Option<&str>,
    ) -> Result<bool, String> {
        Err("Symbol attribute toggle is not supported by this engine".into())
    }
    fn justify_text(
        &mut self,
        _actor: &str,
        _ids: &[u64],
        _horiz: HorizJustify,
    ) -> Result<usize, String> {
        Err("Text justification is not supported by this engine".into())
    }
    fn copy_pad_settings(&mut self, _pad_id: u64) -> Result<PadSettings, String> {
        Err("Pad settings are not supported by this engine".into())
    }
    fn apply_pad_settings_to(
        &mut self,
        _actor: &str,
        _pad_ids: &[u64],
        _src: &PadSettings,
    ) -> Result<usize, String> {
        Err("Pad settings are not supported by this engine".into())
    }
    fn push_pad_settings_from(
        &mut self,
        _actor: &str,
        _pad_id: u64,
        _filter: PushPadFilter,
    ) -> Result<usize, String> {
        Err("Pad settings are not supported by this engine".into())
    }
    fn inspect_swap_pad_nets(&mut self, _pad_ids: &[u64]) -> Result<Vec<String>, String> {
        Err("Swap Pad Nets is not supported by this engine".into())
    }
    fn swap_pad_nets(
        &mut self,
        _actor: &str,
        _pad_ids: &[u64],
        _include_connected_pads: bool,
    ) -> Result<usize, String> {
        Err("Swap Pad Nets is not supported by this engine".into())
    }
    fn inspect_swap_gate_nets(&mut self, _pad_ids: &[u64]) -> Result<Vec<String>, String> {
        Err("Swap Gate Nets is not supported by this engine".into())
    }
    fn swap_gate_nets(
        &mut self,
        _actor: &str,
        _pad_ids: &[u64],
        _include_connected_pads: bool,
    ) -> Result<usize, String> {
        Err("Swap Gate Nets is not supported by this engine".into())
    }
    fn commit_apply_design_block(
        &mut self,
        _actor: &str,
        _diff: &apply_design_block::ApplyBoardDiff,
    ) -> Result<(), String> {
        Err("Apply Design Block Layout is not supported by this engine".into())
    }
    fn edit_table(
        &mut self,
        _actor: &str,
        _ids: &[u64],
        _op: TableOp,
        _cursor: Option<XY>,
    ) -> Result<bool, String> {
        Err("Table editing is not supported by this engine".into())
    }
    fn export_table_csv(&self, _ids: &[u64], _sheet_path: Option<&str>) -> Result<String, String> {
        Err("Table CSV export is not supported by this engine".into())
    }
    fn chamfer_corner(&mut self, _actor: &str, _ids: &[u64], _cursor: XY) -> Result<(), String> {
        Err("Chamfer Corner is not supported by this engine".into())
    }
    fn board_sheet_paths(&mut self) -> Result<Vec<(String, String)>, String> {
        Ok(vec![])
    }
    fn board_select(&mut self, _op: &BoardSelectOp) -> Result<Vec<u64>, String> {
        Err("Board selection operations are not supported by this engine".into())
    }
    fn connection(&mut self, ids: &[u64], reach: Option<Reach>) -> Result<Vec<u64>, String>;
    fn drawings(&mut self) -> Result<tidy_drawings::Drawings, String>;
    fn numbered(&mut self) -> Result<Vec<reannotate::Numbered>, String>;
    fn rings(&mut self) -> Result<Vec<unused_pads::Ring>, String>;
    fn counting(&mut self, path: &Path) -> Result<statistics::Counting, String>;
    fn counted(&self, ids: &[u64], _entered: Option<u64>) -> Vec<u64> {
        ids.to_vec()
    }
    fn question(&mut self, _path: &Path, _item: u64, _other: Option<u64>, _layer: &str, _units: &str) -> Result<resolution::Question, String> {
        Err("This engine does not tell what limits an item".into())
    }
    fn rule_question(&mut self, _path: &Path, _rules: &str, _name: &str) -> Result<resolution::Question, String> {
        Err("This engine does not tell what a rule is about".into())
    }
    fn all_copper_pieces(&mut self) -> Result<cleanup::Copper, String>;
    fn drop_sites(&mut self) -> Result<Vec<teardrops::Site>, String>;
    fn looks(&mut self, id: u64) -> Result<(Vec<pads::Look>, bool), String>;
    fn pad_at(&mut self, at: XY, tolerance: f64, layer: &str) -> Result<Option<(u64, usize)>, String>;
    fn lines(&mut self) -> Result<Vec<Line>, String>;
    fn spots(&mut self, ids: &[u64], parts: bool) -> Result<Vec<Spot>, String>;
    fn facing(&mut self, ids: &[u64]) -> Result<Vec<u64>, String>;
    fn nearest_open(&mut self, ids: &[u64]) -> Result<Vec<u64>, String>;
    fn figure(&mut self, id: u64) -> Result<Option<Drawn>, String>;
    fn footprint_curves(&mut self, id: u64, layer: &str) -> Result<Vec<crate::editors::corners::Figure>, String>;
    fn pivot(&mut self, ids: &[u64], turn: bool) -> Result<Pivot, String>;
    fn orientation(&mut self, ids: &[u64]) -> Result<f64, String>;
    fn pulled(&mut self, ids: &[u64]) -> Result<Pulled, String>;
    fn slant_wires(&mut self, free: bool);
    fn zones(&mut self) -> Result<Vec<ZoneLine>, String>;
    fn board_zone_names_by_id(&self) -> Result<Vec<(u64, String)>, String> {
        Ok(Vec::new())
    }
    fn merging(&mut self, ids: &[u64]) -> Result<Merging, String>;
    fn corners(&mut self, ids: &[u64], how: crate::editors::tools::Corner) -> Result<Tally, String>;
    fn mending(&mut self, ids: &[u64], how: crate::editors::tools::Mend) -> Result<usize, String>;
    fn own_pads(&self, id: u64) -> Vec<u64>;
    fn pad_place(&self, id: u64) -> Result<(u64, usize), String>;
    fn whole_stacks(&mut self, ids: &[u64]) -> Result<Vec<u64>, String>;
    fn stack_at(&mut self, ids: &[u64]) -> Result<Option<via_stacks::Placed>, String>;
    fn stitch_plan(&mut self, edit: &Edit) -> Result<Option<stitching::Plan>, String>;
    fn restitch(&mut self, actor: &str, label: &str, again: &stitching::Again) -> Result<Option<u64>, String>;
    fn stitched_after(&mut self, zones: &[String]) -> Result<Vec<stitching::Again>, String>;
    fn stitched_among(&mut self, ids: &[u64]) -> Result<Vec<stitching::Again>, String>;
    fn stitchings(&mut self) -> Result<Vec<stitching::Placed>, String>;
    fn stitched_by(&mut self, id: u64) -> Result<Option<u64>, String>;
    fn generators(&mut self) -> Result<Vec<stitching::Generator>, String>;
    fn drafted(&mut self, area: &crate::editors::stitching::Area, changes: &[(String, String)]) -> Result<(crate::editors::stitching::Area, Properties), String>;
    fn take_repour(&mut self) -> Vec<String>;
    fn retune(&mut self, actor: &str, label: &str, again: &tuning::Retune) -> Result<tuning::Retuned, String>;
    fn stack_footing(&mut self, stack: &Stack, at: XY, grid: XY, reach: f64) -> Result<via_stacks::Footing, String>;
    fn stack_fits(&mut self, net: &str, stack: &Stack, steps: usize) -> Result<bool, String>;
    fn outset_sources(&mut self, id: u64) -> Result<Vec<(String, outset::Source)>, String>;
    fn wires(&mut self, ids: &[u64]) -> Result<Vec<[XY; 2]>, String>;
    fn wire_labels(&mut self, ids: &[u64]) -> Result<Vec<(u64, usize, XY)>, String>;
    fn net_sizes(&mut self, path: &Path, nets: std::collections::BTreeSet<String>) -> Result<std::collections::HashMap<String, NetSizes>, String>;
    fn undo(&mut self, actor: &str) -> Result<(), String>;
    fn redo(&mut self, actor: &str) -> Result<(), String>;
    fn layers(&mut self) -> Result<Vec<LayerInfo>, String>;
    /// What there is to say of an item. The net on a sheet is the one found last when names are `known`, else
    /// `NET_LATER`. With `None` it is looked up, which can take long.
    fn properties_with(&mut self, id: u64, known: Option<bool>) -> Result<Properties, String>;
    fn properties(&mut self, id: u64) -> Result<Properties, String> {
        self.properties_with(id, None)
    }
    fn custom_property_names(&mut self, _id: u64) -> Vec<String> {
        vec![]
    }
    fn tried(&mut self, id: u64, changes: &[(String, String)]) -> Result<Properties, String>;
}

impl Common {
    fn path(&self) -> std::sync::MutexGuard<'_, PathBuf> {
        self.path.lock().unwrap_or_else(|e| e.into_inner())
    }
}
/// Whether a test goes on here, in a process with no other. All tests of one share what is open, and a schematic
/// that another opens or changes can be news for the nets of this one. If not, it was run in one of its own.
#[cfg(test)]
pub(crate) fn test_by_itself() -> bool {
    let name = std::thread::current().name().unwrap_or("main").to_owned();
    if name == "main" || std::env::var_os("KICAD_BLOOD_TEST_BY_ITSELF").is_some() {
        return true;
    }
    let run = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &name, "--nocapture"])
        .env("KICAD_BLOOD_TEST_BY_ITSELF", "1")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&run.stdout) + String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success() && said.contains("1 passed"), "{said}");
    false
}
fn lock_opened() -> std::sync::MutexGuard<'static, Vec<Opened>> {
    OPENED.lock().unwrap_or_else(|e| e.into_inner())
}
/// The open document at `path`, if there is one.
fn find_opened<'a>(all: &'a [Opened], path: &Path) -> Option<&'a Opened> {
    let real = fs::canonicalize(path).ok();
    all.iter().rev().filter(|o| o.origin.strong_count() > 0).find(|o| {
        let at = o.place.path().clone();
        at == path || real.is_some() && fs::canonicalize(at).ok() == real
    })
}
fn opened_at<T>(path: &Path, f: impl FnOnce(&Opened) -> Option<T>) -> Option<T> {
    let mut all = lock_opened();
    all.retain(|o| o.origin.strong_count() > 0);
    find_opened(&all, path).and_then(f)
}
/// Avoid waiting for an agent when the host considers releasing an idle editor.
pub(crate) fn try_idle_turn() -> Option<agents::Turn> {
    agents::person_now()
}
/// Blocking turn for user/host lifecycle operations (like `Close`) that must wait for any
/// active agent call to finish rather than failing transiently.
pub(crate) fn person_turn() -> agents::Turn {
    agents::person()
}

/// See `Document::mark`.
pub type Mark = (u64, u64, Option<u64>);

/// The open files with unsaved changes, those of agents too, in all panes. A file whose changes were all
/// undone may still be among them.
pub fn unsaved_files() -> Vec<PathBuf> {
    let open: Vec<_> = lock_opened().iter().filter_map(|o| {
        let origin = o.origin.upgrade()?;
        let kept = *o.place.kept_over.lock().unwrap_or_else(|e| e.into_inner());
        let kept = kept.is_some() && kept == agents::saved_stamp(origin.handle()).or(o.stamp);
        Some((origin, o.place.path().clone(), kept))
    }).collect();
    open.into_iter().filter(|(origin, _, kept)| *kept || origin.unsaved().unwrap_or(true)).map(|(_, path, _)| path).collect()
}
/// Schematic sheets with unsaved changes that no view has open: agents edit the sheets of an open schematic
/// without opening them here. An error when the engine cannot say now, which is not the same as none.
pub(crate) fn unsaved_apart() -> Result<Vec<PathBuf>, String> {
    Ok(unsaved_apart_at()?.into_iter().map(|(path, _)| path).collect())
}
/// The same with a number for each that changes when the sheet does.
pub(crate) fn unsaved_apart_at() -> Result<Vec<(PathBuf, u64)>, String> {
    let _turn = agents::person();
    let docs = agents::snapshot_engine_docs()?;
    let open: Vec<String> = lock_opened()
        .iter()
        .filter_map(|o| {
            let origin = o.origin.upgrade()?;
            // Until the engine has attached it, it knows nothing of what agents changed in that sheet before.
            if !agents::attached(origin.handle()) {
                return None;
            }
            Some(agents::attached_doc_key(origin.handle(), &o.place.path()))
        })
        .collect();
    Ok(docs.modified_docs().iter()
        .filter(|d| d.modified && d.kind == "sch" && !open.contains(&agents::exact_doc_key(&d.path)))
        .map(|d| (d.path.clone(), d.seq))
        .collect())
}
/// Refuses, before anything is written, when `save_apart` of these files would also write a changed sheet that is
/// not among the `chosen` ones: an engine without `save-one-sheet` saves the sheets below along.
pub(crate) fn saves_only(files: &[PathBuf], chosen: &[PathBuf]) -> Result<(), String> {
    let _turn = agents::person();
    if !files.iter().any(|f| f.extension().is_some_and(|e| e == "kicad_sch")) {
        return Ok(());
    }
    let mut apart = unsaved_apart()?;
    // The engine names them with / on Windows too.
    let among: Vec<String> = files.iter().map(|f| agents::exact_doc_key(f)).collect();
    apart.retain(|f| among.contains(&agents::exact_doc_key(f)));
    if apart.is_empty() || agents::saves_one_sheet()? {
        return Ok(());
    }
    let docs = agents::snapshot_engine_docs()?;
    // By the engine's own copies, changed or not: a file can be newer, or not there yet.
    let held: HashMap<String, (&Path, bool)> = docs.modified_docs().iter().filter(|d| d.kind == "sch").map(|d| (agents::exact_doc_key(&d.path), (d.path.as_path(), d.modified))).collect();
    if held.len() < docs.modified_docs().iter().filter(|d| d.kind == "sch").count() {
        return Err("Nothing was saved. The file names of two sheets differ only in / and \\".into());
    }
    let chosen: Vec<String> = chosen.iter().map(|f| agents::exact_doc_key(f)).collect();
    let mut along = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut left = apart;
    for file in left.clone() {
        left.extend(top_sheets_beside(&file)?);
    }
    while let Some(file) = left.pop() {
        let key = agents::exact_doc_key(&file);
        if !seen.insert(key.clone()) {
            continue;
        }
        // The engine drops `..` before it reads, so `gone/../x` is found without a folder `gone`.
        let file = PathBuf::from(&key);
        let text = match held.get(&key) {
            Some((path, changed)) => {
                if *changed && !chosen.contains(&key) {
                    along.insert(file.file_name().unwrap_or_default().to_string_lossy().into_owned());
                }
                agents::engine_text(path)?
            }
            None => match fs::read_to_string(&file) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                read => read.map_err(|e| format!("{}: {e}", file.display()))?,
            },
        };
        let sheet = crate::editors::sexpr::parse(&text).map_err(|e| format!("{}: {e}", file.display()))?;
        let dir = file.parent().unwrap_or(Path::new(""));
        // An older engine takes the last of several file names, and one with spaces around it as it is.
        let names = sheet.all("sheet").flat_map(|s| s.all("property")).filter(|p| crate::editors::sexpr::is_sheet_file(&p.arg(0)));
        for name in names {
            left.extend(sheet_files(dir, &name.arg(1)));
        }
    }
    if along.is_empty() {
        return Ok(());
    }
    Err(format!("Nothing was saved. This version of the engine would also save {}. Save the whole schematic instead", along.into_iter().collect::<Vec<_>>().join(", ")))
}
/// What a sheet's file name can mean in this folder: as it is written, without the spaces around it, and with `/`
/// for a backslash, which an older engine takes for a letter of the name outside Windows.
fn sheet_files(dir: &Path, name: &str) -> Vec<PathBuf> {
    let slashes = name.replace('\\', "/");
    let mut names = vec![name, name.trim(), &slashes, slashes.trim()];
    names.sort();
    names.dedup();
    names.into_iter().filter(|n| !n.is_empty()).map(|n| dir.join(n)).collect()
}
/// The top sheets that projects in this sheet's folder list: an older engine's save of any sheet goes through them all.
fn top_sheets_beside(sheet: &Path) -> Result<Vec<PathBuf>, String> {
    let dir = sheet.parent().unwrap_or(Path::new("."));
    let mut out = vec![];
    for entry in fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let file = entry.map_err(|e| format!("{}: {e}", dir.display()))?.path();
        if file.extension().is_some_and(|e| e == "kicad_pro") {
            let bytes = fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
            // The engine takes one it cannot read for a project without any.
            let project = jsonc::parse(&bytes).unwrap_or_default();
            let tops = project["schematic"]["top_level_sheets"].as_array().into_iter().flatten();
            for name in tops.filter_map(|t| t["filename"].as_str()) {
                out.extend(sheet_files(dir, name));
            }
        }
    }
    Ok(out)
}
/// Saves those of these files that `unsaved_apart` still names. One that cannot be written does not keep the
/// others from it.
pub(crate) fn save_apart(files: &[PathBuf]) -> Result<(), String> {
    if files.is_empty() {
        return Ok(());
    }
    let _turn = agents::person();
    let mut failed = vec![];
    for file in files {
        // An older engine's save takes the sheets below along.
        let key = agents::exact_doc_key(file);
        if unsaved_apart()?.iter().any(|f| agents::exact_doc_key(f) == key) && let Err(why) = agents::save_engine_document(file, "sch") {
            failed.push(format!("{}: {why}", file.file_name().unwrap_or_default().to_string_lossy()));
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
}
/// What the engine says of these files as they stand, with what is unsaved in those that are open. `None`
/// when none is. Answers are kept by `input` and the first file's revision, so `input` has to tell apart
/// what the others hold.
fn ask_open(files: &[PathBuf], op: &str, mut input: Value) -> Result<Option<Value>, String> {
    let open: Vec<_> = files.iter().filter_map(|f| Some((f.to_string_lossy(), opened_at(f, |o| o.origin.upgrade())?))).collect();
    let Some((first, origin)) = open.first() else { return Ok(None) };
    for (_, o) in &open {
        agents::hand_over(o.handle())?;
    }
    input["path"] = first.as_ref().into();
    input["docs"] = open.iter().map(|(file, o)| (file.to_string(), Value::from(o.handle().to_string()))).collect::<serde_json::Map<_, _>>().into();
    origin.ask(op, &input).map(Some)
}
/// Another schematic that is open. What is unsaved in it counts for the nets of the project.
struct OpenSheet {
    path: PathBuf,
    origin: Arc<dyn Origin>,
    revision: u64,
    /// A copy that the netlist is made from instead, so that the document is free meanwhile.
    read_as: Option<u64>,
}
/// The open schematics but the one at `path`, in the view found last where there are several.
fn sheets_beside(path: &Path) -> Vec<OpenSheet> {
    let open = schematics_beside(path).into_iter();
    open.filter_map(|(path, origin)| origin.revision().ok().map(|revision| OpenSheet { path, origin, revision, read_as: None })).collect()
}
/// The same without their revisions, so none is missing when its cannot be read.
fn schematics_beside(path: &Path) -> Vec<(PathBuf, Arc<dyn Origin>)> {
    let real = |p: &Path| agents::canonical_path(p).unwrap_or_else(|_| p.to_owned());
    let open: Vec<_> = lock_opened().iter().rev().filter_map(|o| Some((o.place.path().clone(), o.origin.upgrade()?))).collect();
    let mut seen = vec![real(path)];
    let mut out = vec![];
    for (path, origin) in open {
        let path = real(&path);
        if path.extension().is_some_and(|e| e == "kicad_sch") && !seen.contains(&path) {
            seen.push(path.clone());
            out.push((path, origin));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}
/// What `text_of` a file depends on: the document and its revision where it is open, else the file.
#[derive(Clone, PartialEq)]
pub(crate) enum TextMark {
    Open(u64, u64),
    Disk(Stamp),
}
pub(crate) fn text_mark(path: &Path) -> Option<TextMark> {
    match opened_at(path, |o| o.origin.upgrade()) {
        Some(origin) => {
            // As `text_of` does: agents' edits may be waiting for it.
            agents::hand_over(origin.handle()).ok()?;
            Some(TextMark::Open(origin.handle(), origin.revision().ok()?))
        }
        None => Stamp::of(path).map(TextMark::Disk),
    }
}
/// The text of a file as it stands: with what is unsaved, when it is open somewhere.
pub(crate) fn text_of(path: &Path) -> Result<String, String> {
    if let Some(origin) = opened_at(path, |o| o.origin.upgrade()) {
        agents::hand_over(origin.handle())?;
        return decode_snapshot(origin.text()?);
    }
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// Stands for the name of a net that is still being looked up.
pub const NET_LATER: &str = "Looking up…";

impl Document {
    pub fn open(path: &Path) -> Result<Self, String> {
        let stamp = Stamp::of(path);
        let engine = open_session(path)?;
        contents::read(path, stamp);
        let mut doc = Self {
            stamp,
            path: path.to_owned(),
            place: Arc::new(Common {
                structure: Mutex::new(None),
                path: Mutex::new(path.to_owned()),
                shared: AtomicBool::new(false),
                opened: engine.revision(),
                saved: AtomicU64::new(engine.revision()),
                kept_over: Mutex::new(None),
                gone: AtomicBool::new(false),
            }),
            saved: SavePoint::at(engine.revision()),
            based: engine.revision(),
            engine,
            news: vec![],
            displaced: vec![],
            notice: None,
            steps: Default::default(),
            kept: vec![],
            pending: None,
            landed: None,
            #[cfg(test)]
            waits: 0,
        };
        // A board that cannot be mended can still be looked at.
        let (parts, numbered) = match doc.mutate(Actor::Person, Step::Edit, |engine, id| engine.mend_parts(id)) {
            Ok(None) => (None, false),
            Ok(Some((told, numbered))) => (Some(told), numbered),
            Err(e) => (Some(format!("An earlier version wrote footprints of this board in a way that KiCad reads wrongly, and they could not be repaired: {e}")), false),
        };
        doc.notice = doc.mutate(Actor::Person, Step::Edit, |engine, id| engine.mend_places(id, path)).unwrap_or_else(|e| {
            Some(format!("KiCad 10 cannot open this board, and it could not be repaired: {e}"))
        });
        let nets = match doc.mutate(Actor::Person, Step::Edit, |engine, id| engine.mend_nets(id, path)) {
            Ok(false) if !numbered => None,
            Ok(_) => Some("KiCad 9 and older could not open this board, as some of its nets had no number. They have one now. Save the board to keep that".to_owned()),
            Err(e) => Some(format!("KiCad 9 and older cannot open this board, and its nets could not be repaired: {e}")),
        };
        let lines = match doc.mutate(Actor::Person, Step::Edit, |engine, id| engine.mend_lines(id, path)) {
            Ok(false) => None,
            Ok(true) => Some("KiCad could not open this file, as it had a line that is too long. It is laid out anew. Save it to keep that".to_owned()),
            Err(e) => Some(format!("KiCad cannot open this file, as it has a line that is too long, and it could not be repaired: {e}")),
        };
        let tables = match doc.mutate(Actor::Person, Step::Edit, |engine, id| engine.mend_tables(id, path)) {
            Ok(false) => None,
            Ok(true) => Some("KiCad 9 and older could not open this file, as its tables had an id of their own. Save it to take that out".to_owned()),
            Err(e) => Some(format!("KiCad 9 and older cannot open this file, as its tables have an id of their own. Saving it takes that out. {e}")),
        };
        let words = match doc.mutate(Actor::Person, Step::Edit, |engine, id| engine.mend_words(id)) {
            Ok(None) => older_words::beyond_saving(path).map(|why| format!("An earlier version wrote something into this file that its own KiCad cannot read, and saving does not repair it: {why}")),
            Ok(Some((kicad, lost))) => {
                let lost = lost.map(|l| format!(". {l}")).unwrap_or_default();
                Some(format!("KiCad {kicad} could not open this file, as an earlier version wrote parts of it in the words of newer files. They are in its own now. Save it to keep that{lost}"))
            }
            Err(e) => Some(format!("KiCad cannot open this file, as an earlier version wrote parts of it in the words of newer files. Saving it after a change puts that right. {e}")),
        };
        let all: Vec<String> = [parts, doc.notice.take(), nets, lines, tables, words].into_iter().flatten().collect();
        doc.notice = (!all.is_empty()).then(|| all.join(". "));
        Ok(doc)
    }
    /// From now on this is what `open_shared` finds for the file, not one that was opened before. Until
    /// then a document from `open` is known to nobody else.
    pub fn publish(&self) {
        if !opened_at(self.path(), |o| Some(Arc::ptr_eq(&o.place, &self.place))).unwrap_or(false) {
            // The latest is the one that is found.
            lock_opened().push(Opened { place: self.place.clone(), origin: self.engine.origin(), steps: self.steps.beside(), stamp: self.stamp });
        }
    }
    /// Another view of this one, published or not.
    pub fn beside(&self) -> Result<Self, String> {
        let origin = self.engine.origin().upgrade().ok_or("The document was closed")?;
        Self::view(origin, self.place.clone(), self.steps.beside(), self.stamp)
    }
    /// Another view of the document when it is already open: with a drawing, and a copy of the sheet, of
    /// its own. What is changed, undone or saved in one is so in all of them, once they have caught up.
    /// A file that someone else wrote is read again, unless changes would be lost.
    pub fn open_shared(path: &Path) -> Result<Self, String> {
        Self::open_or_join(path, false)
    }
    /// The same for a pane, which looks at the file itself: what is open is shown as it is, so that all
    /// its panes go over to a new file together.
    pub fn join(path: &Path) -> Result<Self, String> {
        Self::open_or_join(path, true)
    }
    fn open_or_join(path: &Path, stale: bool) -> Result<Self, String> {
        loop {
            let was = find_opened(&lock_opened(), path).map(|o| Arc::as_ptr(&o.place) as usize);
            if let Some(view) = Self::view_of(path, stale)? {
                return Ok(view);
            }
            let doc = Self::open(path)?;
            let mut all = lock_opened();
            // Another thread may have opened it meanwhile.
            if find_opened(&all, path).is_some_and(|o| Some(Arc::as_ptr(&o.place) as usize) != was) {
                drop(all);
                continue;
            }
            all.push(Opened { place: doc.place.clone(), origin: doc.engine.origin(), steps: doc.steps.beside(), stamp: doc.stamp });
            drop(all);
            // With what agents changed before it was opened. When the engine is busy now, the next one who
            // edits, saves or reads the document tries again, and is told.
            let mut doc = doc;
            let _ = doc.turn();
            return Ok(doc);
        }
    }
    fn view_of(path: &Path, stale: bool) -> Result<Option<Self>, String> {
        let Some((origin, place, steps, stamp)) = opened_at(path, |o| Some((o.origin.upgrade()?, o.place.clone(), o.steps.beside(), o.stamp))) else {
            return Ok(None);
        };
        let doc = Self::view(origin, place, steps, stamp)?;
        Ok((stale || doc.saved.dirty(doc.engine.revision()) || !doc.written_elsewhere()).then_some(doc))
    }
    fn view(origin: Arc<dyn Origin>, place: Arc<Common>, steps: steps::Steps, stamp: Option<Stamp>) -> Result<Self, String> {
        let _turn = agents::person();
        place.shared.store(true, Ordering::Relaxed);
        let engine = origin.view()?;
        let revision = engine.revision();
        let path = place.path().clone();
        let mut doc = Self { path, saved: SavePoint::at(place.opened), based: place.saved.load(Ordering::Relaxed), place, engine, stamp, news: vec![], displaced: vec![], notice: None, steps, kept: vec![], pending: None, landed: None, #[cfg(test)] waits: 0 };
        // The log tells what was done, and the steps know which revision was which step.
        if revision != doc.place.opened {
            let saved = doc.place.saved.load(Ordering::Relaxed);
            let changes = doc.engine.since(doc.place.opened)?;
            if changes.last().map(|c| c.revision) != Some(revision) {
                doc.track_log(&changes, revision);
            }
            for c in changes {
                doc.track_change(&c);
                if c.revision == saved {
                    doc.saved = SavePoint::at(saved);
                }
            }
            if !doc.engine.has_redo() {
                doc.steps.clear_redo();
            }
        }
        if !doc.engine.unsaved()? {
            doc.saved = SavePoint::at(revision);
        } else if agents::handed(doc.engine.handle()) {
            doc.saved.unreachable = true;
        }
        Ok(doc)
    }
    /// Whether its file was opened anew since, because someone else had written it.
    pub fn superseded(&self) -> bool {
        let path = self.place.path().clone();
        opened_at(&path, |o| Some(!Arc::ptr_eq(&o.place, &self.place))).unwrap_or(false)
    }
    /// Changes when the document does, or is saved, in any of its views once they have caught up.
    pub fn mark(&self) -> Mark {
        // The revisions of a board that was replaced as a whole start again. Then the engine's save point differs.
        (self.engine.revision(), self.place.saved.load(Ordering::Relaxed), self.engine.saved_revision().unwrap_or(None))
    }
    /// Whether no other view shows it.
    pub fn alone(&self) -> bool {
        self.engine.views() < 2
    }
    /// The engine's number for the open document, the same in all of its views.
    pub fn handle(&self) -> u64 {
        self.engine.handle()
    }
    /// Whether it is a view of the same open document.
    pub fn same_as(&self, other: &Self) -> bool {
        self.engine.handle() == other.engine.handle()
    }
    /// It may have been saved under another name in another view.
    fn follow_name(&mut self) {
        let place = self.place.path();
        if *place != self.path {
            self.path = place.clone();
        }
    }
    /// Whether the person has something to undo, and to redo.
    pub fn steps(&self) -> (bool, bool) {
        if self.has_pending_commit() {
            return (true, false);
        }
        (self.user_step(false).is_some(), self.user_step(true).is_some())
    }
    pub fn history(&self) -> &steps::Steps {
        &self.steps
    }
    /// Takes back the last step as if it had never been.
    pub fn take_back(&mut self) -> Result<(), String> {
        self.settle();
        self.undo()?;
        self.steps.forget();
        Ok(())
    }
    /// Resolve an editable top-level UUID or an unambiguous reference.
    pub fn find(&mut self, address: &str) -> Result<u64, String> {
        self.settle();
        let _turn = agents::person();
        let found = self.engine.find(address);
        if found.is_err() && self.behind()? {
            // Perhaps an agent has just made it.
            drop(self.turn()?);
            return self.engine.find(address);
        }
        found
    }
    /// What the canvas draws for a review. Ask again after an edit.
    pub fn review(&mut self, focus: &ReviewFocus) -> Result<Review, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.review(focus)
    }
    /// The items with these UUIDs, and the pads. What the editor does not draw is left out.
    pub fn placed(&self, ids: &[String]) -> (Vec<u64>, Vec<Child>) {
        self.engine.placed(ids)
    }
    /// A pad or pin, by UUID or as `U3.5`.
    pub fn child(&mut self, address: &str) -> Result<Child, String> {
        let _turn = self.turn()?;
        self.engine.child(address)
    }
    /// Every pad or drawn pin of a part with this number.
    pub fn with_number(&self, part: u64, number: &str) -> Result<Vec<u64>, String> {
        self.engine.with_number(part, number)
    }
    /// What an edit that places something would place, as it looks after the flips and turns that follow it.
    pub fn ghost(&mut self, edits: &[Edit]) -> Result<Vec<Item>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.ghost(edits)
    }
    /// The clipboard's text as Paste Special has it pasted here.
    pub fn special_clip(&mut self, clip: &str, how: References, no_nets: bool) -> Result<String, String> {
        let _turn = self.turn()?;
        self.engine.special_clip(clip, how, no_nets)
    }
    /// The shapes of the hidden pins and the hidden fields of a sheet.
    pub fn unseen(&mut self, pins: bool, icons: bool, fields: bool) -> Result<Vec<Item>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.unseen(pins, icons, fields)
    }
    /// The marks beside the names of pins that have alternates, on a sheet.
    pub fn pin_icons(&self) -> Result<Vec<Item>, String> {
        let _turn = agents::person();
        self.engine.pin_icons()
    }
    /// Which unit of which part a symbol is.
    pub fn unit_of(&self, id: u64) -> Result<Unit, String> {
        let _turn = agents::person();
        self.engine.unit_of(id)
    }
    /// What a net class would know the net of an item by. A bus is all of its nets.
    pub fn class_net(&mut self, id: u64) -> Result<Option<String>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.class_net(id)
    }
    /// Exact bus/labeled/local-name classification of a schematic item for Create Bus Alias.
    pub fn bus_alias_item(&mut self, id: u64) -> Result<Option<BusAliasItem>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.bus_alias_item(id)
    }
    /// Resolved schematic highlight target (bus or scalar net) for an item under the cursor.
    pub fn sch_highlight_target(&mut self, id: u64) -> Result<Option<SchHighlightTarget>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.sch_highlight_target(id)
    }
    /// Recompute the full schematic highlight key list (parent buses / expanded bus members)
    /// for a saved connection key against current `SheetNets`.
    /// The nets of the project's pins, and which copy of the sheet the names are for.
    pub fn nets_of_pins(&mut self) -> Result<(String, crate::editors::schematic_review::PinNets), String> {
        let _turn = self.turn()?;
        self.engine.nets_of_pins()
    }
    pub fn sch_highlight_nets_for(&mut self, conn: &str, bus_members: bool) -> Result<Vec<String>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.sch_highlight_nets_for(conn, bus_members)
    }
    /// The nets of the board, or of the whole project of a schematic.
    pub fn all_nets(&mut self) -> Result<Vec<String>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.all_nets()
    }
    /// The pins of all symbols on the sheet, with the label that each has to itself.
    pub fn swappable(&mut self) -> Result<std::sync::Arc<Vec<Swappable>>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.swappable()
    }
    /// The pins of the sheets on this one, each by the number it is selected by.
    pub fn sheet_pin_spots(&mut self) -> Result<Vec<(u64, PinSpot)>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.sheet_pin_spots()
    }
    /// What an edit of whole items takes when these are chosen on a sheet, some of which may be pins.
    pub fn in_place_of_pins(&self, ids: &[u64]) -> Result<Vec<u64>, String> {
        self.engine.in_place_of_pins(ids)
    }
    /// The name of a sheet's pin as the file has it.
    pub fn pin_name(&self, id: u64) -> Result<String, String> {
        self.engine.pin_name(id)
    }
    /// The item that a piece belongs to, or the item itself.
    pub fn owner(&self, id: u64) -> Result<u64, String> {
        self.engine.owner(id)
    }
    /// Resolve table cell UUID strings to their visible cell piece IDs.
    pub fn table_cells_for_uuids(&self, uuids: &std::collections::HashSet<String>) -> Vec<u64> {
        self.engine.table_cells_for_uuids(uuids)
    }
    /// Return `(owner_table_id, row, col)` for a table cell piece ID.
    pub fn table_cell_grid_pos(&self, id: u64) -> Option<(u64, usize, usize)> {
        self.engine.table_cell_grid_pos(id)
    }
    /// Return all visible cell piece IDs in the rectangular block between cells `a` and `b`.
    pub fn table_cell_range(&self, a: u64, b: u64) -> Option<Vec<u64>> {
        self.engine.table_cell_range(a, b)
    }
    /// Paste a clipboard table into selected table cells (returns `Ok(false)` if not applicable).
    pub fn paste_into_table_cells(&mut self, cell_ids: &[u64], clip_text: &str) -> Result<bool, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.paste_into_table_cells(actor, cell_ids, clip_text)
        })
    }
    /// What a mirror takes of these, and what it leaves alone.
    pub fn mirrorable(&mut self, ids: &[u64], slanted: bool) -> Result<(Vec<u64>, Skipped), String> {
        let _turn = self.turn()?;
        self.engine.mirrorable(ids, slanted)
    }
    /// Which way in x leads out of the sheet that has a pin here on its left or right side.
    pub fn out_of_sheet(&mut self, at: XY) -> Result<Option<f64>, String> {
        let _turn = self.turn()?;
        self.engine.out_of_sheet(at)
    }
    /// The ends on a sheet that nothing is connected to, where a click starts a wire.
    pub fn free_ends(&mut self) -> Result<Vec<LooseEnd>, String> {
        let _turn = self.turn()?;
        self.engine.free_ends()
    }
    /// The labels that change places when these units of a part exchange theirs.
    pub fn unit_labels(&mut self, ids: &[u64]) -> Result<Vec<Vec<u64>>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.unit_labels(ids)
    }
    /// The nets in a bus as its sheet names them, and the point of it nearest to `near`.
    pub fn bus_nets(&mut self, id: u64, near: XY) -> Result<(XY, Vec<String>), String> {
        self.settle();
        let _turn = agents::person();
        self.engine.bus_nets(id, near)
    }
    /// The fields that every symbol of the schematic is offered, and whether each is shown.
    pub fn field_templates(&self) -> Vec<(String, bool)> {
        self.engine.field_templates()
    }
    /// What a setting of a schematic's item can be, when it is one of a few.
    pub fn sheet_choices(&self, id: u64, key: &str, now: &str) -> Vec<String> {
        let _turn = agents::person();
        self.engine.sheet_choices(id, key, now)
    }
    /// What the file has an item as, for a pad, pin or text of a part too.
    pub fn filed(&self, id: u64) -> Result<Filed, String> {
        self.engine.filed(id)
    }
    pub fn uuid(&self, id: u64) -> Result<String, String> {
        self.engine.uuid(id)
    }
    /// Whether `uuid` has one, without writing it out.
    pub fn has_uuid(&self, id: u64) -> bool {
        self.engine.has_uuid(id)
    }
    pub fn part_sides(&self, ids: &[u64]) -> HashMap<u64, Option<bool>> {
        self.engine.part_sides(ids)
    }
    /// The document for this thread alone, up to date with what agents did. Hold it for as long as
    /// the answer to one call matters to the next.
    pub fn turn(&mut self) -> Result<agents::Turn, String> {
        self.settle();
        let turn = agents::person();
        self.follow_name();
        agents::hand_over(self.engine.handle())?;
        if self.behind()? {
            let from = self.engine.revision();
            self.engine.refresh()?;
            let changes = self.engine.since(from)?;
            let unsaved = self.engine.unsaved_known()?;
            self.took(changes, unsaved);
        } else if self.served() && self.saved.dirty(self.engine.revision()) && !self.engine.unsaved_known()? {
            // An agent saved it.
            self.saved = SavePoint::at(self.engine.revision());
        }
        self.rebase()?;
        Ok(turn)
    }
    /// For what is known here and no move changes: `turn`, unless moves are still being made.
    fn turn_unless_moving(&mut self) -> Result<Option<agents::Turn>, String> {
        if self.has_pending_commit() { Ok(None) } else { self.turn().map(Some) }
    }
    /// Another view or an agent has saved it, perhaps as it was some steps ago: changes count from there now.
    fn rebase(&mut self) -> Result<(), String> {
        let saved = match self.engine.saved_revision()? {
            Some(revision) => revision,
            None => self.place.saved.load(Ordering::Relaxed),
        };
        if saved == self.based {
            return Ok(());
        }
        let revision = self.engine.revision();
        self.saved = SavePoint::at(revision);
        if saved > revision {
            // None of its revisions is on disk.
            self.saved.unreachable = true;
        } else if self.engine.unsaved_known()? {
            let changes = self.engine.since(saved)?;
            self.saved = SavePoint::at(saved);
            for c in &changes {
                self.saved.record(c.revision, c.replay_of);
            }
            // Taking steps back does not lead to what the file has.
            self.saved.unreachable |= agents::handed(self.engine.handle());
        }
        self.based = saved;
        Ok(())
    }
    /// Items are changed by UUID, so only an edit that looks at what is under a point needs to
    /// catch up first.
    fn turn_for(&mut self, edit: &Edit) -> Result<agents::Turn, String> {
        self.settle();
        match edit {
            Edit::Move { .. } | Edit::Rotate { .. } | Edit::Delete { .. } | Edit::SetProperty { .. } => {
                let turn = agents::person();
                agents::hand_over(self.engine.handle())?;
                Ok(turn)
            }
            _ => self.turn(),
        }
    }
    /// The document for this thread alone, as it was last read. `None` when someone else has it.
    pub fn turn_now(&self) -> Option<agents::Turn> {
        if self.has_pending_commit() {
            return None;
        }
        agents::person_now()
    }
    /// Whether agents have changed it since it was read.
    pub fn behind(&mut self) -> Result<bool, String> {
        // Its own moves are no news.
        if self.has_pending_commit() {
            return Ok(false);
        }
        // Should the engine have been too busy for it when this was opened.
        agents::hand_over(self.engine.handle())?;
        if !self.served() {
            return Ok(false);
        }
        let _turn = agents::person();
        Ok(self.engine.current()? != self.engine.revision())
    }
    /// To catch up on another thread: `reader().read()` there, then `install` here.
    pub fn reader(&self) -> Reader {
        self.engine.reader()
    }
    /// What the names of the nets on this sheet have to be looked up for, which can take a second in a large
    /// project. `None` when they are known, and on a board.
    pub fn nets_wanted(&self) -> Option<NetsKey> {
        // Only a board has moves that are still being made.
        if self.has_pending_commit() {
            return None;
        }
        let _turn = agents::person();
        self.engine.nets_wanted()
    }
    /// To look them up on another thread: `nets_reader().read()` there, then `install_nets` here.
    pub fn nets_reader(&self) -> NetsReader {
        self.engine.nets_reader()
    }
    pub fn install_nets(&mut self, reader: &mut NetsReader) -> bool {
        self.engine.install_nets(reader)
    }
    pub fn install(&mut self, reader: Reader) {
        self.settle();
        self.follow_name();
        if let Some((changes, unsaved)) = self.engine.install(reader) {
            self.took(changes, unsaved);
        }
    }
    fn track_log(&mut self, changes: &[Change], revision: u64) {
        if changes.last().map(|c| c.revision) != Some(revision) {
            // Blood reports an empty log for a gap beyond its 4096-event
            // window. Old step IDs can no longer be matched to this stack.
            if self.saved.observed != revision {
                self.steps = steps::Steps::default();
                self.saved.unreachable = true;
            }
            return;
        }
        for c in changes {
            self.track_change(c);
        }
    }

    fn track_change(&mut self, c: &Change) {
        self.saved.record(c.revision, c.replay_of);
        if c.redo_cleared {
            self.steps.clear_redo();
        }
        if c.actor.is_empty() {
            if c.undo {
                self.steps.replay(c.redo, c.replay_of, c.revision);
            } else {
                self.steps.edit(c.revision);
            }
        }
    }

    fn took(&mut self, changes: Vec<Change>, unsaved: bool) {
        let revision = self.engine.revision();
        self.track_log(&changes, revision);
        if !unsaved {
            self.saved = SavePoint::at(revision);
        } else if agents::handed(self.engine.handle()) {
            // Agents may have saved in between. Taking steps back does not lead to what the file has.
            self.saved.unreachable = true;
        }
        if !self.engine.has_redo() {
            self.steps.clear_redo();
        }
        self.news.extend(changes);
    }
    /// Whether it can change other than here: agents may be editing it through the KiCad API, or it has more views.
    pub fn served(&self) -> bool {
        let doc = self.engine.handle();
        self.place.shared.load(Ordering::Relaxed) || agents::attached(doc) || agents::handed(doc)
    }
    /// Whether the file no longer holds what was read or written here. Gone counts too.
    pub fn written_elsewhere(&self) -> bool {
        let path = self.place.path().clone();
        match self.saved_stamp() {
            Some(known) => Stamp::of(&path).is_none_or(|now| now != known && !contents::same(&path, known, now)),
            None => Stamp::of(&path).is_some(),
        }
    }
    /// The file as someone else wrote it since it was read or written here. Not when it holds the same: for a
    /// large one that is known only when this is asked again.
    pub(crate) fn outside(&self) -> Option<Stamp> {
        let path = self.place.path().clone();
        let now = Stamp::of(&path)?;
        let Some(known) = self.saved_stamp() else { return Some(now) };
        if now == known {
            // Saved by an agent, or opened while it was being written.
            contents::read_soon(&path, now);
            return None;
        }
        (contents::same_soon(&path, known, now) != Some(true)).then_some(now)
    }
    /// The stamps that were and are, when the file has another one than what was read or written here, whatever it holds.
    fn stamped_anew(&self) -> Option<(Stamp, Stamp)> {
        self.saved_stamp().zip(Stamp::of(&self.place.path())).filter(|(was, now)| was != now)
    }
    /// The next save may replace `seen`, which someone else wrote, and until then the document is
    /// unsaved. False when the file has been changed again.
    pub(crate) fn keep_over(&mut self, seen: Stamp) -> bool {
        if self.outside() != Some(seen) {
            return false;
        }
        self.know(seen);
        *self.place.kept_over.lock().unwrap_or_else(|e| e.into_inner()) = Some(seen);
        contents::read(&self.place.path().clone(), Some(seen));
        true
    }
    /// Takes note of a file that only looks changed: another time or number, and the bytes that were read or written here. It waits
    /// for the disk when nothing else tells.
    fn know_touched(&mut self) {
        let Some((was, now)) = self.stamped_anew() else { return };
        let path = self.place.path().clone();
        if contents::same(&path, was, now) { self.touched(was, now) }
    }
    /// The same for who looks now and then: false while the file is still being read.
    pub(crate) fn know_touched_soon(&mut self) -> bool {
        let Some((was, now)) = self.stamped_anew() else { return true };
        let path = self.place.path().clone();
        let Some(same) = contents::same_soon(&path, was, now) else { return false };
        if same { self.touched(was, now) }
        true
    }
    fn touched(&mut self, was: Stamp, now: Stamp) {
        self.know(now);
        // What the person keeps this document over is still what is there.
        let mut kept = self.place.kept_over.lock().unwrap_or_else(|e| e.into_inner());
        if *kept == Some(was) { *kept = Some(now) }
    }
    /// For a save of a file that is not there any more: an error the first time, and then whether it is to be written anew.
    fn write_anew(&self) -> Result<bool, String> {
        if self.place.path().symlink_metadata().is_ok() {
            self.place.gone.store(false, Ordering::Relaxed);
            return Ok(false);
        }
        if self.place.gone.swap(true, Ordering::Relaxed) { return Ok(true) }
        Err(format!("{} no longer exists on disk. Save again to write it anew.", self.path.display()))
    }
    /// `seen` was written by someone else, but says what the document does.
    pub(crate) fn know(&mut self, seen: Stamp) {
        self.stamp = Some(seen);
        let path = self.place.path().clone();
        contents::read_soon(&path, seen);
        agents::saved(self.engine.handle(), &path, self.stamp);
    }
    /// Whether what is on disk is what the person keeps this document over.
    fn keeping(&self) -> bool {
        let kept = *self.place.kept_over.lock().unwrap_or_else(|e| e.into_inner());
        kept.is_some() && kept == self.saved_stamp()
    }
    fn saved_stamp(&self) -> Option<Stamp> {
        agents::saved_stamp(self.engine.handle()).or(self.stamp)
    }
    /// Stop agents from editing it, before it is closed. Not while another view shows it.
    pub fn withdraw(&mut self) {
        self.settle();
        if self.engine.views() < 2 {
            agents::withdraw(self.engine.handle());
        }
        self.engine.give_up();
    }
    /// Claims made through the KiCad API, and the copies of those made here.
    pub fn claims(&self) -> Vec<agents::Claim> {
        agents::claims(self.engine.handle())
    }
    pub fn forget_claims(&self, tokens: &[u64]) {
        agents::forget(self.engine.handle(), tokens);
    }
    pub fn take_news(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.news)
    }
    pub fn take_displaced(&mut self) -> Vec<String> {
        std::mem::take(&mut self.displaced)
    }
    pub fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn revision(&self) -> u64 {
        self.engine.revision()
    }
    /// Areas are [left, top, right, bottom] in mm. Only local human input
    /// should use None, which asks Blood to take over overlapping claims.
    pub fn claim(
        &mut self,
        actor: Option<&str>,
        ids: &[u64],
        areas: &[[f64; 4]],
        ttl_ms: u64,
    ) -> Result<u64, String> {
        self.settle();
        let _turn = agents::person();
        self.engine
            .claim(Actor::from_optional(actor)?, ids, areas, ttl_ms)
    }
    pub fn heartbeat(
        &mut self,
        actor: Option<&str>,
        token: u64,
        ttl_ms: u64,
    ) -> Result<(), String> {
        self.settle();
        let _turn = agents::person();
        self.engine
            .heartbeat(Actor::from_optional(actor)?.blood_id(), token, ttl_ms)
    }
    pub fn release(&mut self, actor: Option<&str>, token: u64) -> Result<(), String> {
        self.settle();
        let _turn = agents::person();
        self.engine
            .release(Actor::from_optional(actor)?.blood_id(), token)
    }
    /// The event page keeps Blood's native UUIDs and nanometres.
    pub fn changes(&mut self, since: u64, limit: u32) -> Result<Value, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.changes(since, limit)
    }
    /// What changed from a revision that was read here to the one that is now. It neither waits nor asks the engine.
    /// None when it cannot be told, and whatever goes by it is made anew.
    pub(crate) fn delta(&self, since: u64) -> Option<std::sync::Arc<Delta>> {
        self.engine.delta(since)
    }
    /// `changes` for another thread, whose turn comes after the person's.
    pub fn changes_later(&self, since: u64, limit: u32) -> impl FnOnce() -> Result<Value, String> + Send + 'static {
        let handle = self.engine.handle();
        move || blood::changes_of(handle, since, limit)
    }
    pub fn conflict(&mut self, actor: Option<&str>) -> Result<Value, String> {
        self.settle();
        let _turn = agents::person();
        self.engine
            .conflict(Actor::from_optional(actor)?.blood_id())
    }
    pub fn notices(&mut self, actor: Option<&str>, clear: bool) -> Result<Value, String> {
        self.settle();
        let _turn = agents::person();
        self.engine
            .notices(Actor::from_optional(actor)?.blood_id(), clear)
    }
    pub fn hold(&mut self, id: u64, on: bool) -> Result<(), String> {
        self.settle();
        let _turn = agents::person();
        self.engine.hold(id, on)
    }
    pub fn zone_query(&mut self, input: &Value) -> Result<Value, String> {
        let _turn = self.turn()?;
        let reply = self.engine.zone_read("QueryNetPoursAndIslands", input)?;
        serde_json::from_str(&reply).map_err(|e| format!("Invalid Blood zone records: {e}"))
    }
    /// Returns one preview S-expression without touching the document.
    pub fn zone_patch(&mut self, input: &Value) -> Result<String, String> {
        let _turn = self.turn()?;
        self.engine.zone_read("zone.patch", input)
    }
    /// Commit contours already validated for electrical clearance and connectivity.
    /// None is reserved for the local user. IPC must supply the originating actor.
    pub fn commit_zones(
        &mut self,
        actor: Option<&str>,
        base_seq: u64,
        replacements: &[Value],
    ) -> Result<(), String> {
        let who = match actor {
            Some(id) => Actor::agent(id)?,
            None => Actor::Person,
        };
        if replacements.is_empty() {
            return Err("No zone replacements".into());
        }
        self.mutate(who, Step::Edit, |engine, id| {
            engine.commit_zones(id, base_seq, replacements)
        })
    }
    /// Eviction must fail closed even if the cached save point looks clean.
    pub(crate) fn clean_for_release(&mut self) -> bool {
        let Ok(_turn) = self.turn() else { return false };
        matches!(self.engine.unsaved(), Ok(false)) && !self.dirty()
    }

    pub fn dirty(&mut self) -> bool {
        if self.has_pending_commit() || self.structure_dirty() || self.keeping() {
            return true;
        }
        if self.served() {
            let _turn = agents::person();
            if self.behind().unwrap_or(true) {
                return true;
            }
            // Also when an agent saved it.
            if !self.engine.unsaved_known().unwrap_or(true) {
                return false;
            }
            if self.rebase().is_err() {
                return true;
            }
        }
        self.saved.dirty(self.engine.revision())
    }
    /// `dirty` after catching up: until then what an agent changed and saved counts as unsaved. For what asks
    /// the person or writes the file, not for each frame.
    pub fn unsaved_now(&mut self) -> bool {
        let _turn = self.turn();
        self.dirty()
    }
    /// Save those with changes. One that cannot be written does not keep the others from it.
    pub fn save_each<'a>(docs: impl Iterator<Item = &'a mut Document>) -> Result<(), String> {
        let failed: Vec<String> = docs
            .filter_map(|doc| {
                if !doc.unsaved_now() {
                    return None;
                }
                let why = doc.save().err()?;
                Some(format!("{}: {why}", doc.path().file_name().unwrap_or_default().to_string_lossy()))
            })
            .collect();
        if failed.is_empty() { Ok(()) } else { Err(failed.join("; ")) }
    }
    /// Render the current in-memory revision, including unsaved edits by every
    /// actor. A snapshot never advances the save point or changes the path.
    pub fn text(&mut self) -> Result<String, String> {
        let _turn = self.turn()?;
        decode_snapshot(self.engine.render()?)
    }
    /// The text as it is written to a file. What its format cannot hold is told.
    fn text_for_file(&mut self) -> Result<String, String> {
        let (text, lost) = older_words::filed(self.text()?)?;
        if lost.is_some() {
            self.notice = lost;
        }
        Ok(text)
    }
    /// An unchanged file needs no save. One that its own KiCad cannot open, and that a save does not put right, is told instead.
    pub(crate) fn nothing_to_save(&self) -> Result<(), String> {
        older_words::beyond_saving(&self.path).map_or(Ok(()), |why| Err(format!("{} was not saved: {why}", self.path.display())))
    }
    /// As in an embedded KiCad nothing is written when nothing changed: an agent's session would take that for another
    /// program's save. A file that someone else wrote is still refused.
    pub fn save_changed(&mut self) -> Result<(), String> {
        // Caught up first: what an agent has already saved is not a change.
        let _turn = self.turn()?;
        self.know_touched();
        if self.dirty() || self.written_elsewhere() { self.save() } else { self.nothing_to_save() }
    }
    /// The first part of a save that does not hold anybody up while the disk is slow: `write` what this gives on
    /// another thread, then `finish_save` with it here. `None` when it is saved already.
    pub fn begin_save(&mut self) -> Result<Option<Saving>, String> {
        let _turn = self.turn()?;
        self.know_touched();
        if !self.dirty() && !self.written_elsewhere() {
            return self.nothing_to_save().map(|()| None);
        }
        // `save` asks about a file that is gone.
        if self.structure_dirty() || !self.engine.saves_behind() || Stamp::of(&self.path).is_none() {
            return self.save().map(|()| None);
        }
        let known = self.saved_stamp();
        replaceable(&self.path, known)?;
        // An agent may hold a chart. That must not keep the rest from being saved.
        let _ = self.mutate(Actor::Person, Step::Edit, |engine, id| engine.write_charts(id));
        let text = self.text_for_file()?;
        Ok(Some(Saving { doc: self.engine.handle(), path: self.path.clone(), text, known, revision: self.engine.revision(), based: self.engine.saved_revision()?, staged: None }))
    }
    /// Puts the written file in place. What was edited meanwhile stays unsaved.
    pub fn finish_save(&mut self, mut saving: Saving) -> Result<(), String> {
        let _turn = self.turn()?;
        if saving.doc != self.engine.handle() || saving.path != self.path {
            return Err(format!("{} was not saved: another file is open in its place", saving.path.display()));
        }
        if self.saved_stamp() != saving.known || self.engine.saved_revision()? != saving.based {
            // Saved again or replaced as a whole meanwhile, by an agent or on the way to closing it.
            return if self.dirty() { Err(format!("{} was saved again or replaced meanwhile. Save once more for the last changes", saving.path.display())) } else { Ok(()) };
        }
        let staged = saving.staged.take().ok_or("The file was not written")?;
        let expected = replaceable(&saving.path, saving.known)?;
        let stamp = staged.place(&saving.path, Some(expected)).map_err(|e| format!("Saving {}: {e}", saving.path.display()))?;
        contents::read(&saving.path, stamp);
        self.place.gone.store(false, Ordering::Relaxed);
        self.engine.mark_saved_at(saving.revision)?;
        agents::saved(self.engine.handle(), &saving.path, stamp);
        self.stamp = stamp;
        self.place.saved.store(saving.revision, Ordering::Relaxed);
        self.rebase()?;
        Ok(())
    }
    pub fn save(&mut self) -> Result<(), String> {
        self.settle();
        let _turn = agents::person();
        self.follow_name();
        self.save_as(&self.path.clone())
    }
    /// Saves over the file whatever it holds now, or where it was when it is gone: the person was told that someone
    /// else wrote it, and chose this. As atomic as any save, and a protected file is still refused.
    pub fn save_force(&mut self) -> Result<(), String> {
        self.settle();
        let _turn = agents::person();
        self.follow_name();
        self.save_to(&self.path.clone(), true)
    }
    /// Does what the person chose about a file that someone else wrote.
    pub fn resolve_conflict(&mut self, how: ConflictResolution) -> Result<Resolved, String> {
        Ok(match how {
            ConflictResolution::Overwrite => {
                self.save_force()?;
                Resolved::Saved
            }
            ConflictResolution::Reload => Resolved::Reloaded(Box::new(Self::open(&self.place.path().clone())?)),
            ConflictResolution::SaveCopy(path) => {
                self.save_copy(&path)?;
                Resolved::Copied(path)
            }
        })
    }
    pub fn save_as(&mut self, path: &Path) -> Result<(), String> {
        self.save_to(path, false)
    }
    /// `force`: also over what someone else wrote to its own file.
    fn save_to(&mut self, path: &Path, force: bool) -> Result<(), String> {
        let _turn = self.turn()?;
        if self.path.extension() != path.extension() {
            return Err("Save As requires the original KiCad file type".into());
        }
        let same_file = path == self.path || fs::canonicalize(path).is_ok_and(|p| {
            fs::canonicalize(&self.path).is_ok_and(|original| p == original)
        });
        if same_file {
            self.know_touched();
        }
        let expected = if same_file && !force && !self.write_anew()? { Some(replaceable(path, self.saved_stamp())?) } else { None };
        // An agent may hold a chart. That must not keep the rest from being saved.
        let _ = self.mutate(Actor::Person, Step::Edit, |engine, id| engine.write_charts(id));
        let text = self.text_for_file()?;
        let stamp = self.write_with_structure(path, text.as_bytes(), expected, same_file, false)?;
        contents::wrote(stamp, text.as_bytes());
        self.place.gone.store(false, Ordering::Relaxed);
        self.engine.mark_saved()?;
        agents::saved(self.engine.handle(), path, stamp);
        self.stamp = stamp;
        self.path = path.to_owned();
        *self.place.path() = path.to_owned();
        self.place.saved.store(self.engine.revision(), Ordering::Relaxed);
        self.saved = SavePoint::at(self.engine.revision());
        self.based = self.engine.revision();
        Ok(())
    }
    /// Writes it as it is here to another file, with what is unsaved. Its own file, name and changes stay. A file
    /// that is there is replaced, but never one that is open.
    pub fn save_copy(&mut self, path: &Path) -> Result<(), String> {
        let _turn = self.turn()?;
        if self.path.extension() != path.extension() {
            return Err("A copy is of the same KiCad file type".into());
        }
        // Also of an agent alone, which could not save its changes any more.
        if opened_at(path, |o| o.origin.upgrade()).is_some() || agents::snapshot_engine_docs()?.has(path) {
            return Err(format!("{} is open. Choose another name for the copy", path.display()));
        }
        let text = self.text_for_file()?;
        self.write_with_structure(path, text.as_bytes(), None, false, true).map(drop)
    }
    /// Show a sheet as it is in this project and place: a sheet used more than once has other
    /// references in each. `path` is the full one, from the root's UUID on. True when the scene has to be read again.
    /// Draws again with what the project file says now.
    pub fn reread_project(&mut self) -> Result<(), String> {
        self.settle();
        let _turn = agents::person();
        self.engine.reread_project()
    }
    pub fn show_copy(&mut self, project: &str, path: &str) -> Result<bool, String> {
        let _turn = self.turn()?;
        self.engine.show_copy(project, path)
    }
    pub(crate) fn sheet_lookup(&self, file: &str) -> String {
        if !file.contains("${") { return file.to_owned(); }
        let root = self.engine.shown_project_dir().zip(self.shown_copy())
            .map(|(dir, (project, _))| dir.join(format!("{project}.kicad_sch")));
        crate::editors::schematic_hierarchy::SheetPaths::load(root.as_deref().unwrap_or(self.path())).resolve(file)
    }
    /// The project and the path of the copy of the sheet that is shown.
    pub fn shown_copy(&self) -> Option<(String, String)> {
        self.engine.shown_copy()
    }
    /// The net of every wire, junction and label of the copy shown, by uuid. A bus goes by its own name.
    pub fn item_nets(&mut self) -> Result<Vec<(String, String)>, String> {
        let _turn = self.turn()?;
        self.engine.item_nets()
    }
    pub(crate) fn field_revision(&mut self) -> Result<u64, String> {
        let _turn = self.turn()?;
        self.engine.current()
    }
    pub(crate) fn remote_keys(&self) -> BTreeSet<String> {
        self.engine.remote_keys()
    }
    pub(crate) fn show_remote(&mut self, fields: HashMap<String, String>) -> Result<bool, String> {
        let _turn = self.turn()?;
        self.engine.show_remote(fields)
    }
    /// Tells the texts of a sheet what page it is and where. True when the scene has to be read again.
    pub fn show_place(&mut self, place: Place) -> Result<bool, String> {
        let _turn = self.turn()?;
        self.engine.show_place(place)
    }
    /// A number that changes when a sheet symbol of a schematic does.
    pub fn sheets_mark(&self) -> u64 {
        self.engine.sheets_mark()
    }
    /// Live in-memory `(symbol_count, wire_count)` for a schematic document.
    pub fn symbol_and_wire_counts(&self) -> (usize, usize) {
        self.engine.symbol_and_wire_counts()
    }
    /// Gives the wires of a schematic the colours of their net classes as they are now. True when
    /// the scene has to be read again.
    pub fn show_classes(&mut self) -> Result<bool, String> {
        let _turn = self.turn()?;
        self.engine.show_classes()
    }
    /// Whether a `reader` has to work out the net class colours of a schematic again.
    pub fn classes_stale(&self) -> bool {
        self.engine.classes_stale()
    }
    /// Whether such a reader changed the drawing since this was last asked.
    pub fn take_redrawn(&mut self) -> bool {
        self.engine.take_redrawn()
    }
    pub fn scene(&mut self) -> Result<Scene, String> {
        self.settle();
        self.engine.scene()
    }
    pub fn hit(&mut self, at: XY, tolerance_mm: f64) -> Result<Option<u64>, String> {
        let _turn = self.turn()?;
        if !at.into_iter().all(f64::is_finite) || !tolerance_mm.is_finite() || tolerance_mm < 0. {
            return Err("Invalid hit-test coordinates or tolerance".into());
        }
        self.engine.hit(at, tolerance_mm)
    }
    /// What is under the cursor among what `scene` shows.
    pub fn hit_seen(&mut self, at: XY, tolerance_mm: f64, scene: &Scene) -> Result<Option<u64>, String> {
        let _turn = self.turn()?;
        if !at.into_iter().all(f64::is_finite) || !tolerance_mm.is_finite() || tolerance_mm < 0. {
            return Err("Invalid hit-test coordinates or tolerance".into());
        }
        self.engine.hit_seen(at, tolerance_mm, scene)
    }
    /// All that is under the cursor among what `scene` shows, the likeliest first.
    pub fn hits_seen(&mut self, at: XY, tolerance_mm: f64, scene: &Scene) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        if !at.into_iter().all(f64::is_finite) || !tolerance_mm.is_finite() || tolerance_mm < 0. {
            return Err("Invalid hit-test coordinates or tolerance".into());
        }
        self.engine.hits_seen(at, tolerance_mm, scene)
    }
    pub fn prefer_active_layer_hits(
        &mut self,
        filtered: &[u64],
        at: XY,
        tolerance_mm: f64,
        view_mm: Option<XY>,
        scene: &Scene,
    ) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        if !at.into_iter().all(f64::is_finite) || !tolerance_mm.is_finite() || tolerance_mm < 0. {
            return Err("Invalid hit-test coordinates or tolerance".into());
        }
        self.engine
            .prefer_active_layer_hits(filtered, at, tolerance_mm, view_mm, scene)
    }
    /// Every net of a board: its class, its parts and its length.
    pub fn net_rows(&mut self) -> Result<Vec<NetRow>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.net_rows(&self.path)
    }
    /// The nets of the last read board that still miss connections.
    pub fn unrouted(&mut self) -> Result<Vec<Unrouted>, String> {
        self.settle();
        self.engine.unrouted()
    }
    pub fn loose(&mut self, ids: &[u64]) -> Result<Vec<Loose>, String> {
        self.settle();
        self.engine.loose(ids)
    }
    pub fn targets(&mut self, net: &str, from: XY) -> Result<Vec<XY>, String> {
        Ok(self.route_targets(net, from, None)?.into_iter().map(|p| p.at).collect())
    }
    /// What a track of `net` that starts at `from` on `layer` can end on.
    pub(crate) fn route_targets(&mut self, net: &str, from: XY, layer: Option<&str>) -> Result<Vec<RouteTarget>, String> {
        self.settle();
        self.engine.targets(net, from, layer)
    }
    /// Only electrical anchors and admissible copper terminate a route.
    pub fn connects(&mut self, at: XY) -> Result<bool, String> {
        let _turn = self.turn()?;
        if !at.into_iter().all(f64::is_finite) {
            return Err("Invalid connection coordinates".into());
        }
        self.engine.connects(at)
    }
    /// Return the selection-filter kind and the item's lock state.
    pub fn kind(&mut self, id: u64) -> Result<(String, bool), String> {
        // A move does not change it, and it is known here.
        let _turn = (!self.has_pending_commit()).then(agents::person);
        let (kind, locked) = self.engine.kind(id)?;
        let kind = match kind.as_str() {
            "segment" => "track".to_owned(),
            "gr_text" => "text".to_owned(),
            _ => kind,
        };
        Ok((kind, locked))
    }
    /// The same kind alone, for asking about tens of thousands of items.
    pub fn word_of(&self, id: u64) -> Result<&'static str, String> {
        Ok(match self.engine.word_of(id)? {
            "segment" => "track",
            "gr_text" => "text",
            kind => kind,
        })
    }
    /// The `Reference` in `properties_now`. That of a footprint is read once and holds until the board changes.
    pub fn reference_of(&mut self, id: u64) -> Result<Option<String>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.reference_of(id)
    }
    /// The footprints of a board that `scene` has, in no special order, as they were when it was last read.
    pub fn part_lines(&mut self, scene: &Scene) -> Result<Vec<PartLine>, String> {
        let _span = crate::profiler::scope("engine", "part_lines");
        self.settle();
        let _turn = agents::person();
        self.engine.part_lines(scene)
    }
    /// Net name and number of pads, including nets with no assigned pads.
    pub fn nets(&mut self) -> Result<Vec<(String, usize)>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.nets()
    }
    /// Where the pads of these parts are, by the part's reference and the pad's net.
    pub fn pads_of(&mut self, parts: &BTreeSet<String>) -> Result<HashMap<(String, String), Vec<XY>>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.pads_of(parts)
    }
    pub fn net_items(&mut self, name: &str) -> Result<Vec<u64>, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.net_items(name)
    }
    fn mutate<T>(
        &mut self,
        actor: Actor<'_>,
        step: Step,
        f: impl Fn(&mut dyn Session, &str) -> Result<T, String>,
    ) -> Result<T, String> {
        self.settle();
        let _turn = agents::person();
        agents::hand_over(self.engine.handle())?;
        let before = self.engine.revision();
        let id = actor.blood_id();
        let mut result = f(self.engine.as_mut(), id);
        if actor == Actor::Person {
            // The person is never locked out. Each round ends one claim.
            for _ in 0..64 {
                if !result.as_ref().is_err_and(|e| e.ends_with(CLAIMED)) {
                    break;
                }
                self.displaced.push(self.engine.take_over()?);
                result = f(self.engine.as_mut(), id);
            }
        }
        let result = result?;
        let revision = self.engine.revision();
        if revision != before {
            if self.served() || revision != before + 1 || !matches!(step, Step::Edit) {
                let mut changes = self.engine.since(before)?;
                if let Some(c) = changes.last_mut() {
                    // Older libraries lack direction but the requested final
                    // operation is known even there.
                    if c.revision == revision && c.undo && c.replay_of == 0 {
                        c.redo = matches!(step, Step::Redo);
                    }
                }
                self.track_log(&changes, revision);
                changes.retain(|c| c.revision < revision);
                self.news.extend(changes);
            } else {
                self.saved.record(revision, 0);
                if actor == Actor::Person {
                    self.steps.edit(revision);
                }
            }
        }
        if !self.engine.has_redo() {
            self.steps.clear_redo();
        }
        agents::ring();
        Ok(result)
    }

    /// Every item of a board, those of footprints left out.
    /// The copper and what touches what, for cleaning it up.
    pub fn drawings(&mut self) -> Result<tidy_drawings::Drawings, String> {
        let _turn = self.turn()?;
        self.engine.drawings()
    }
    /// The footprints of a board, to number them by where they are.
    pub fn numbered(&mut self) -> Result<Vec<reannotate::Numbered>, String> {
        let _turn = self.turn()?;
        self.engine.numbered()
    }
    /// The vias and pads of a board that can go without copper where nothing joins them.
    pub fn rings(&mut self) -> Result<Vec<unused_pads::Ring>, String> {
        let _turn = self.turn()?;
        self.engine.rings()
    }
    /// The board, to be counted without keeping the document busy.
    pub fn counting(&mut self) -> Result<statistics::Counting, String> {
        let _turn = self.turn()?;
        let path = self.path.clone();
        self.engine.counting(&path)
    }
    /// These items as KiCad counts a selection: a group in the scope of `entered` is one.
    pub fn counted(&mut self, ids: &[u64], entered: Option<u64>) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        Ok(self.engine.counted(ids, entered))
    }
    /// What limits `item`, or it and `other`. The answer can be worked out on another thread.
    pub fn question(&mut self, item: u64, other: Option<u64>, layer: &str, units: &str) -> Result<resolution::Question, String> {
        let _turn = self.turn()?;
        let path = self.path.clone();
        self.engine.question(&path, item, other, layer, units)
    }
    /// What the rule of this name is about; with no name, whether `rules` can be read.
    pub fn rule_question(&mut self, rules: &str, name: &str) -> Result<resolution::Question, String> {
        let _turn = self.turn()?;
        let path = self.path.clone();
        self.engine.rule_question(&path, rules, name)
    }
    pub fn copper(&mut self) -> Result<cleanup::Copper, String> {
        let _turn = self.turn()?;
        self.engine.all_copper_pieces()
    }
    /// The pads of a footprint, in the order of the file, and whether it is on the back.
    pub fn looks(&mut self, id: u64) -> Result<(Vec<pads::Look>, bool), String> {
        let _turn = self.turn()?;
        self.engine.looks(id)
    }
    /// The footprint whose pad is here, and which of its pads it is. One on `layer` comes first.
    pub fn pad_at(&mut self, at: XY, tolerance: f64, layer: &str) -> Result<Option<(u64, usize)>, String> {
        let _turn = self.turn()?;
        self.engine.pad_at(at, tolerance, layer)
    }
    /// The pads and vias that can have teardrops.
    pub fn drop_sites(&mut self) -> Result<Vec<teardrops::Site>, String> {
        let _turn = self.turn()?;
        self.engine.drop_sites()
    }
    pub fn lines(&mut self) -> Result<Vec<Line>, String> {
        let _turn = self.turn()?;
        self.engine.lines()
    }
    /// Where these items are, and all footprints when `parts`.
    pub fn spots(&mut self, ids: &[u64], parts: bool) -> Result<Vec<Spot>, String> {
        let _turn = self.turn()?;
        self.engine.spots(ids, parts)
    }
    /// How many corners this would make, and how many do not fit.
    pub fn corners(&mut self, ids: &[u64], how: crate::editors::tools::Corner) -> Result<Tally, String> {
        let _turn = self.turn()?;
        self.engine.corners(ids, how)
    }
    /// How many of these would be left as they are.
    pub fn mending(&mut self, ids: &[u64], how: crate::editors::tools::Mend) -> Result<usize, String> {
        let _turn = self.turn()?;
        self.engine.mending(ids, how)
    }
    /// These with the rest of every microvia stack that one of them belongs to.
    /// The footprint of a chosen pad, and which of its pads it is.
    /// The pads of a footprint in the order of its file, and none for anything else.
    pub fn own_pads(&self, id: u64) -> Vec<u64> {
        self.engine.own_pads(id)
    }
    pub fn pad_place(&self, id: u64) -> Result<(u64, usize), String> {
        self.engine.pad_place(id)
    }
    pub fn whole_stacks(&mut self, ids: &[u64]) -> Result<Vec<u64>, String> {
        if self.has_pending_commit() && self.engine.no_stacks() {
            return Ok(ids.to_vec());
        }
        let _turn = self.turn()?;
        self.engine.whole_stacks(ids)
    }
    /// The microvia stack that these belong to.
    pub fn stack_at(&mut self, ids: &[u64]) -> Result<Option<via_stacks::Placed>, String> {
        let _turn = self.turn()?;
        self.engine.stack_at(ids)
    }
    /// What a stack put down at `at`, or on the grid at `grid`, starts on. `stack_fits` goes by its net's rules.
    pub fn stack_footing(&mut self, stack: &Stack, at: XY, grid: XY, reach: f64) -> Result<via_stacks::Footing, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.stack_footing(stack, at, grid, reach)
    }
    /// Whether the first `steps` vias of a stack have room, and the tracks between them.
    pub fn stack_fits(&mut self, net: &str, stack: &Stack, steps: usize) -> Result<bool, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.stack_fits(net, stack, steps)
    }
    /// What an outset can go around: a drawing, or the pads of a footprint with their numbers.
    pub fn outset_sources(&mut self, id: u64) -> Result<Vec<(String, outset::Source)>, String> {
        let _turn = self.turn()?;
        self.engine.outset_sources(id)
    }
    /// The ends of these wires, buses or drawn lines of a sheet.
    pub fn wires(&mut self, ids: &[u64]) -> Result<Vec<[XY; 2]>, String> {
        let _turn = self.turn()?;
        self.engine.wires(ids)
    }
    /// The labels that lie on these wires and buses and are not locked: which, on which of them, where.
    pub fn wire_labels(&mut self, ids: &[u64]) -> Result<Vec<(u64, usize, XY)>, String> {
        let _turn = self.turn()?;
        self.engine.wire_labels(ids)
    }
    /// Which of these zones can become one.
    pub fn merging(&mut self, ids: &[u64]) -> Result<Merging, String> {
        let _turn = self.turn()?;
        self.engine.merging(ids)
    }
    pub fn zones(&mut self) -> Result<Vec<ZoneLine>, String> {
        let _turn = self.turn()?;
        self.engine.zones()
    }
    /// `(id, name)` for every top-level board zone (excluding footprint zones).
    pub fn board_zone_names_by_id(&mut self) -> Result<Vec<(u64, String)>, String> {
        let _turn = self.turn()?;
        self.engine.board_zone_names_by_id()
    }
    /// Match KiCad's `BOARD::MakeUniqueZoneName` (`pcbnew/board.cpp:1512`).
    pub fn make_unique_zone_name(base: &str, used: &mut std::collections::HashSet<String>) -> String {
        blood::clipboard::make_unique_zone_name(base, used)
    }
    /// Take hold of a track, a via or several tracks at `at`, for `drag_lead`. `None` for anything else.
    pub fn hold_track(&mut self, ids: &[u64], at: XY, free: bool, alone: bool) -> Result<Option<Held>, String> {
        let _turn = self.turn()?;
        self.engine.hold_track(ids, at, free, alone)
    }
    /// Where KiCad takes hold of these tracks for the mouse at `at`, which the grid puts at `grid`.
    pub fn grab_point(&mut self, ids: &[u64], at: XY, grid: XY) -> Result<XY, String> {
        let _turn = self.turn()?;
        self.engine.grab_point(ids, at, grid)
    }
    /// The same for footprints, or for vias, tracks and footprints together; `free` leaves the tracks at any angle.
    pub fn hold_block(&mut self, ids: &[u64], at: XY, free: bool) -> Result<Option<Held>, String> {
        let _turn = self.turn()?;
        self.engine.hold_block(ids, at, free)
    }
    pub fn drag_lead(&mut self, held: &Held, to: XY, way: Way) -> Result<Dragged, String> {
        let _turn = self.turn()?;
        self.engine.drag_lead(held, to, way)
    }
    /// How `tracks` lie when they are spread around the part of the track `root` between `from` and `to`, `distance` mm
    /// apart. Not clear where one of them finds no way.
    pub fn spread_lead(&mut self, root: u64, tracks: &[u64], from: XY, to: XY, distance: f64) -> Result<Dragged, String> {
        let _turn = self.turn()?;
        self.engine.spread_lead(root, tracks, from, to, distance)
    }
    /// Whether wires that are dragged on a sheet slant from now on instead of bending.
    pub fn slant_wires(&mut self, free: bool) {
        self.engine.slant_wires(free);
    }
    /// What comes along when these are dragged on a sheet.
    pub fn pulled(&mut self, ids: &[u64]) -> Result<Pulled, String> {
        let _turn = self.turn()?;
        self.engine.pulled(ids)
    }
    /// What these turn about, or mirror at.
    pub fn pivot(&mut self, ids: &[u64], turn: bool) -> Result<Pivot, String> {
        let _turn = self.turn()?;
        self.engine.pivot(ids, turn)
    }
    /// The one angle that these stand at together, first chosen first.
    pub fn orientation(&mut self, ids: &[u64]) -> Result<f64, String> {
        let _turn = self.turn()?;
        self.engine.orientation(ids)
    }
    /// The points of a zone or a drawing. None for what has none to take hold of.
    pub fn figure(&mut self, id: u64) -> Result<Option<Drawn>, String> {
        let _turn = self.turn()?;
        self.engine.figure(id)
    }
    pub(crate) fn footprint_curves(&mut self, id: u64, layer: &str) -> Result<Vec<crate::editors::corners::Figure>, String> {
        let _turn = self.turn()?;
        self.engine.footprint_curves(id, layer)
    }
    /// For each pad, track and via of these, the footprint that its shortest open connection leads to.
    pub fn nearest_open(&mut self, ids: &[u64]) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        self.engine.nearest_open(ids)
    }
    /// The footprints at the other end of the ratsnest from these.
    pub fn facing(&mut self, ids: &[u64]) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        self.engine.facing(ids)
    }
    /// What the net classes ask of these nets.
    pub fn net_sizes(&mut self, nets: std::collections::BTreeSet<String>) -> Result<std::collections::HashMap<String, NetSizes>, String> {
        let _turn = self.turn()?;
        self.engine.net_sizes(&self.path, nets)
    }
    /// Skip hits that belong to no group, such as a track over a pad.
    pub(crate) fn group_member_at(&mut self, at: XY, tolerance: f64, scene: &Scene) -> Result<Option<u64>, String> {
        let _turn = self.turn()?;
        self.engine.group_member_at(at, tolerance, scene)
    }
    /// The smallest enclosing PCB group and all its non-group members.
    /// With expand set, selecting all members steps out to the next parent.
    pub fn parent_group(&mut self, ids: &[u64], expand: bool) -> Result<Option<(u64, Vec<u64>)>, String> {
        let _turn = self.turn()?;
        self.engine.parent_group(ids, expand)
    }
    pub fn direct_parent_group(&mut self, id: u64) -> Result<Option<u64>, String> {
        let _turn = self.turn()?;
        Ok(self.engine.direct_parent_group(id))
    }
    pub fn child_group_in(&mut self, id: u64, entered: Option<u64>) -> Result<Option<u64>, String> {
        let _turn = self.turn()?;
        Ok(self.engine.child_group_in(id, entered))
    }
    pub fn is_group_ancestor(&mut self, ancestor: u64, descendant: u64) -> Result<bool, String> {
        let _turn = self.turn_unless_moving()?;
        Ok(self.engine.is_group_ancestor(ancestor, descendant))
    }
    pub fn is_group(&mut self, id: u64) -> Result<bool, String> {
        let _turn = self.turn_unless_moving()?;
        Ok(self.engine.is_group(id))
    }
    pub fn group_leaves(&mut self, ids: &[u64]) -> Result<Vec<u64>, String> {
        let _turn = self.turn_unless_moving()?;
        Ok(self.engine.group_leaves(ids))
    }
    pub fn promote_in_group(&mut self, ids: &[u64], entered: Option<u64>) -> Result<Vec<u64>, String> {
        let _turn = self.turn_unless_moving()?;
        Ok(self.engine.promote_in_group(ids, entered))
    }
    pub fn promote_contained_in_group(
        &mut self,
        ids: &[u64],
        entered: Option<u64>,
        group_fits: &dyn Fn(u64, &[(u64, usize)]) -> bool,
    ) -> Result<Vec<u64>, String> {
        let _turn = self.turn_unless_moving()?;
        Ok(self.engine.promote_contained_in_group(ids, entered, group_fits))
    }
    pub fn enter_group_target(&mut self, ids: &[u64], entered: Option<u64>) -> Result<Option<u64>, String> {
        let _turn = self.turn_unless_moving()?;
        Ok(self.engine.enter_group_target(ids, entered))
    }
    pub fn group_op(&mut self, op: GroupOp) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.group_op(actor, &op)
        })
    }
    pub fn selection_uuids(&mut self, ids: &[u64], entered: Option<u64>) -> Result<Vec<String>, String> {
        let _turn = self.turn()?;
        self.engine.selection_uuids(ids, entered)
    }
    pub(crate) fn inspect_group_properties(&mut self, ids: &[u64], entered: Option<u64>) -> Result<GroupPropertiesInfo, String> {
        let _turn = self.turn()?;
        self.engine.inspect_group_properties(ids, entered)
    }
    pub(crate) fn edit_group_properties(
        &mut self,
        target_uuid: &str,
        name: &str,
        locked: Option<bool>,
        lib_id: &str,
        keep_members: Option<&[String]>,
    ) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.edit_group_properties(actor, target_uuid, name, locked, lib_id, keep_members)
        })
    }
    pub(crate) fn toggle_footprint_attr(
        &mut self,
        ids: &[u64],
        flag: FootprintAttr,
        active_variant: Option<&str>,
    ) -> Result<bool, String> {
        let _turn = self.turn()?;
        let engine_variant = if active_variant.is_none() {
            agents::current_variant(self.engine.handle(), 3)?
        } else {
            None
        };
        let eff_variant = active_variant.or(engine_variant.as_deref());
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.toggle_footprint_attr(actor, ids, flag, eff_variant)
        })
    }
    pub(crate) fn cycle_body_style(&mut self, id: u64) -> Result<Option<u32>, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.cycle_body_style(actor, id)
        })
    }
    pub(crate) fn clear_variant_symbol(
        &mut self,
        id: u64,
        sheet_path: Option<&str>,
        variant_root: Option<&Path>,
        active_variant: Option<&str>,
    ) -> Result<bool, String> {
        let _turn = self.turn()?;
        let engine_variant = if active_variant.is_none() {
            match variant_root {
                Some(root) => agents::current_variant_for_path(root, 1)?,
                None => agents::current_variant(self.engine.handle(), 1)?,
            }
        } else {
            None
        };
        let Some(vname) = active_variant
            .or(engine_variant.as_deref())
            .filter(|s| !s.is_empty())
        else {
            return Err("Clear Variant Symbol requires an active design variant.".into());
        };
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.clear_variant_symbol(actor, id, sheet_path, vname)
        })
    }
    pub(crate) fn remove_constraints(
        &mut self,
        ids: &[u64],
        entered_group: Option<u64>,
    ) -> Result<usize, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.remove_constraints(actor, ids, entered_group)
        })
    }
    pub(crate) fn remove_constraint_uuids(&mut self, uuids: &[String]) -> Result<usize, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.remove_constraint_uuids(actor, uuids)
        })
    }
    pub(crate) fn is_power_symbol(&mut self, id: u64) -> Result<bool, String> {
        let _turn = self.turn()?;
        self.engine.is_power_symbol(id)
    }
    pub(crate) fn toggle_symbol_attr(
        &mut self,
        ids: &[u64],
        attr: SymbolAttr,
        sheet_path: Option<&str>,
        variant_root: Option<&Path>,
        active_variant: Option<&str>,
    ) -> Result<bool, String> {
        let _turn = self.turn()?;
        let engine_variant = if active_variant.is_none() {
            match variant_root {
                Some(root) => agents::current_variant_for_path(root, 1)?,
                None => agents::current_variant(self.engine.handle(), 1)?,
            }
        } else {
            None
        };
        let eff_variant = active_variant.or(engine_variant.as_deref());
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.toggle_symbol_attr(actor, ids, attr, sheet_path, eff_variant)
        })
    }
    pub(crate) fn justify_text(
        &mut self,
        ids: &[u64],
        horiz: HorizJustify,
    ) -> Result<usize, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.justify_text(actor, ids, horiz)
        })
    }
    pub(crate) fn copy_pad_settings(&mut self, pad_id: u64) -> Result<PadSettings, String> {
        let _turn = self.turn()?;
        self.engine.copy_pad_settings(pad_id)
    }
    pub(crate) fn apply_pad_settings_to(
        &mut self,
        pad_ids: &[u64],
        src: &PadSettings,
    ) -> Result<usize, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.apply_pad_settings_to(actor, pad_ids, src)
        })
    }
    pub(crate) fn push_pad_settings_from(
        &mut self,
        pad_id: u64,
        filter: PushPadFilter,
    ) -> Result<usize, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.push_pad_settings_from(actor, pad_id, filter)
        })
    }
    pub(crate) fn inspect_swap_pad_nets(&mut self, pad_ids: &[u64]) -> Result<Vec<String>, String> {
        let _turn = self.turn()?;
        self.engine.inspect_swap_pad_nets(pad_ids)
    }
    pub(crate) fn swap_pad_nets(
        &mut self,
        pad_ids: &[u64],
        include_connected_pads: bool,
    ) -> Result<usize, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.swap_pad_nets(actor, pad_ids, include_connected_pads)
        })
    }
    pub(crate) fn inspect_swap_gate_nets(&mut self, pad_ids: &[u64]) -> Result<Vec<String>, String> {
        let _turn = self.turn()?;
        self.engine.inspect_swap_gate_nets(pad_ids)
    }
    pub(crate) fn swap_gate_nets(
        &mut self,
        pad_ids: &[u64],
        include_connected_pads: bool,
    ) -> Result<usize, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.swap_gate_nets(actor, pad_ids, include_connected_pads)
        })
    }
    pub(crate) fn commit_apply_design_block(
        &mut self,
        diff: &apply_design_block::ApplyBoardDiff,
    ) -> Result<(), String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.commit_apply_design_block(actor, diff)
        })
    }
    pub(crate) fn edit_table(
        &mut self,
        ids: &[u64],
        op: TableOp,
        cursor: Option<XY>,
    ) -> Result<bool, String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.edit_table(actor, ids, op, cursor)
        })
    }
    pub(crate) fn export_table_csv(
        &mut self,
        ids: &[u64],
        sheet_path: Option<&str>,
    ) -> Result<String, String> {
        let _turn = self.turn()?;
        self.engine.export_table_csv(ids, sheet_path)
    }
    pub(crate) fn chamfer_corner(&mut self, ids: &[u64], cursor: XY) -> Result<(), String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, actor| {
            engine.chamfer_corner(actor, ids, cursor)
        })
    }
    pub fn board_sheet_paths(&mut self) -> Result<Vec<(String, String)>, String> {
        let _turn = self.turn()?;
        self.engine.board_sheet_paths()
    }
    pub(crate) fn board_select(&mut self, op: BoardSelectOp) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        self.engine.board_select(&op)
    }
    /// The tracks and vias joined to these items: up to the next junction, pad or whatever adds
    /// something, or exactly `reach` far.
    pub fn connection(&mut self, ids: &[u64], reach: Option<Reach>) -> Result<Vec<u64>, String> {
        let _turn = self.turn()?;
        self.engine.connection(ids, reach)
    }
    /// The items as text for the clipboard. On a board `from` is the place they are held by.
    pub fn copy_out(&mut self, ids: &[u64], from: XY) -> Result<String, String> {
        let _turn = self.turn()?;
        self.engine.copy_out(ids, from)
    }
    /// What the texts among the items say, as they are shown: a line for each.
    pub fn said(&mut self, ids: &[u64]) -> Result<String, String> {
        let _turn = self.turn()?;
        self.engine.said(ids)
    }
    pub fn apply(&mut self, edit: &Edit) -> Result<Vec<u64>, String> {
        self.apply_as(Actor::Person, edit)
    }
    fn apply_as(&mut self, actor: Actor<'_>, edit: &Edit) -> Result<Vec<u64>, String> {
        let _span = crate::profiler::scope("engine", "doc_apply");
        let _turn = self.turn_for(edit)?;
        if matches!(edit, Edit::FillZones) {
            return self.pour_all(actor);
        }
        if let Some(plan) = self.engine.stitch_plan(edit)? {
            return self.apply_stitched(actor, edit, plan);
        }
        self.mutate(actor, Step::Edit, |engine, id| engine.apply(id, edit))
    }
    /// A board's `general`, `layers` or `setup`, as it is now.
    pub fn section(&self, name: &str) -> Result<crate::editors::sexpr::Sexpr, String> {
        let _turn = agents::person();
        self.engine.section(name)
    }
    /// The format that this board is written in.
    pub fn board_version(&self) -> Result<i64, String> {
        let _turn = agents::person();
        self.engine.board_version()
    }
    /// A clipboard with a new `drill_map`, `drill_chart` or `stackup_table`, and the layer it is for.
    pub fn new_drawing(&mut self, kind: &str, layer: &str) -> Result<(String, String), String> {
        let _turn = self.turn()?;
        self.engine.new_drawing(kind, layer)
    }
    /// Replace some of those sections in one undo step.
    pub fn put_sections(&mut self, label: &str, sections: &[crate::editors::sexpr::Sexpr]) -> Result<(), String> {
        self.mutate(Actor::Person, Step::Edit, |engine, id| engine.put_sections(id, label, sections))
    }
    /// Add or replace top-level S-expression items in one undo step.
    pub(crate) fn put_items(&mut self, label: &str, items: Vec<crate::editors::sexpr::Sexpr>, spare: &[String]) -> Result<(), String> {
        let _turn = self.turn()?;
        self.mutate(Actor::Person, Step::Edit, |engine, id| engine.put_items(id, label, items.clone(), spare))
    }
    pub fn undo(&mut self) -> Result<(), String> {
        self.settle();
        if self.replay_structure(false)? { return Ok(()); }
        self.mutate(Actor::Person, Step::Undo, |engine, id| engine.undo(id))
    }
    pub fn redo(&mut self) -> Result<(), String> {
        self.settle();
        if self.replay_structure(true)? { return Ok(()); }
        self.mutate(Actor::Person, Step::Redo, |engine, id| engine.redo(id))
    }
    pub fn apply_actor(&mut self, actor: &str, edit: &Edit) -> Result<Vec<u64>, String> {
        self.apply_as(Actor::agent(actor)?, edit)
    }
    pub fn undo_actor(&mut self, actor: &str) -> Result<(), String> {
        self.mutate(Actor::agent(actor)?, Step::Undo, |engine, id| {
            engine.undo(id)
        })
    }
    pub fn redo_actor(&mut self, actor: &str) -> Result<(), String> {
        self.mutate(Actor::agent(actor)?, Step::Redo, |engine, id| {
            engine.redo(id)
        })
    }
    pub fn layers(&mut self) -> Result<Vec<LayerInfo>, String> {
        self.engine.layers()
    }
    pub fn properties(&mut self, id: u64) -> Result<Properties, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.properties(id)
    }
    /// The same without looking up the net on a sheet: it is `NET_LATER` unless the names are `known`, see
    /// `nets_wanted`, which is asked once for many items as it looks at all files around.
    pub fn properties_now(&mut self, id: u64, known: bool) -> Result<Properties, String> {
        let _span = crate::profiler::scope("engine", "properties_now");
        self.settle();
        let _turn = agents::person();
        self.engine.properties_with(id, Some(known))
    }
    pub fn custom_property_names(&mut self, id: u64) -> Vec<String> {
        self.settle();
        let _turn = agents::person();
        self.engine.custom_property_names(id)
    }
    /// What could be edited of a board's item if these properties were set, one after the other. Nothing changes.
    pub fn tried(&mut self, id: u64, changes: &[(String, String)]) -> Result<Properties, String> {
        self.settle();
        let _turn = agents::person();
        self.engine.tried(id, changes)
    }
    pub fn check(&mut self) -> Result<Vec<Marker>, String> {
        let report = self.start_check()?.run()?;
        self.markers(&report)
    }
}

pub mod agents;
mod deferred;
pub use deferred::{Done, Landed};
pub(crate) use deferred::{Act, First, Until, Work};
mod annotate;
pub(crate) mod ems;
pub(crate) mod jsonc;
pub mod steps;
mod structure_file;
mod blood;
#[cfg(test)]
pub(crate) use blood::asked;
use blood::older_words;
pub(crate) use blood::delta::Delta;
pub use blood::Joining;
pub use blood::part_names::PartLine;
pub use blood::OptimizedTracks;
pub use blood::board_edits::{LengthUnit, angle_expr, length_in};
pub use blood::{BackKind, BackLine, BackOptions, SchematicUpdate, plan_back_annotation, BoardUpdate, UpdateKind, UpdateLine, UpdateOptions, import_netlist_default_options, FootprintLine, FootprintPlan, Placed, Shelf, Taking, PadChanges, apply_mod_to_board_footprint, padstack, Child, FILL_STALE, Fill, Filled, NetsKey, NetsReader, Reader, length, Loose, NetRow, RouteTarget, Unrouted};
mod checks;
mod contents;
pub(crate) mod drawing_import;
pub(crate) mod image_outlines;
pub(crate) mod specctra_ses;
pub use annotate::{Annotation, Numbering, annotate_sheet_files};
use blood::open_session;
pub use blood::net_tree;
pub use blood::paste_special::{References, clear_taken_for_sheet};
pub use blood::clipboard::append_board::{
    AppendBoardOptions, Appended, LayerLoss, LayerMapRow, LayerPlan, appended, appended_for,
    appended_with_layers, appended_with_options,
    count_layer_losses, count_remap_effects, duplicate_targets, fits_on, leftover_mapped_layers,
    parse_append_items, plan_append_layers, preview_layer_losses,
};
pub use blood::clipboard::import_sheet::{
    DesignBlockPlaceOptions, design_block_anchor, imported, imported_design_block, unique_group_name,
};
pub use blood::clipboard::{Glimpse, counted_clip, glimpse, glimpse_after, is_symbol_clip};
pub use blood::arrange::Spot;
pub use blood::on_pins::{PinSpot, leads};
pub use blood::{loose_ends::LooseEnd, mirrored::Skipped, pin_swaps::Swappable};
pub(crate) use blood::renew;
pub use blood::ref_suffix::Suffixes;
pub use blood::bulk::{Class, DruArea, DruRule, Line, NetSizes, dru_areas_from_lines, parse_dru_rules, resolve_track_width, resolve_via_size};
pub(crate) use blood::look::{dashes, picked, symbol_hatch};
pub(crate) use blood::sheet_settings::{color as read_color, color_name};
pub(crate) use blood::cleanup;
pub use blood::{outset, pads, resolution, statistics, stitching, tuning, teardrops, via_stacks};
pub(crate) use blood::look::pattern as net_pattern;
/// The nets that a bus of this name has by itself, without aliases.
pub(crate) fn bus_members(name: &str) -> Vec<String> {
    blood::sheet_nets::members(name, &HashMap::new())
}
pub(crate) use blood::{reannotate, tidy_drawings, unused_pads};
pub use blood::Ruled;
pub use blood::corner_cuts::Tally;
pub(crate) use blood::pictures::clipping as picture_clip;
pub(crate) use blood::plates::choices as plate_choices;
pub use blood::zone_shapes::Merging;
pub use blood::connection::Reach;
pub use blood::dimensions::Dimension;
pub use blood::units::{Unit, placed_units};
pub(crate) use blood::unit_letter;
pub(crate) use blood::dimensions;
pub(crate) use blood::ellipses;
pub(crate) use blood::corner_cuts::center as arc_center;
pub use blood::figures::{Drawn, ZoneLine};
pub(crate) use blood::figures;
pub(crate) use blood::board_edits::NEW_NET;
pub use blood::pieces::{is_pad, is_piece, is_sheet_field, is_table_cell};
pub use blood::pivots::Pivot;
pub(crate) use blood::pivots::clip_angle;
pub use blood::sheet_drag::{Pulled, Swing};
pub use blood::track_drag::{Dragged, Held};
pub(crate) use blood::new_copies;
pub(crate) use blood::{text_vars::{Place, of_part as part_field, expand as expand_text, evaluate as evaluate_text, of_project, plain as net_shown, today, field_templates, is_unset}, clipboard::{part_units, references}, placement::{footprint_files, library_footprints, library_symbols}, back_nets::stacked as stacked_pins, sheet_nets::{BusAliasItem, SchHighlightTarget, is_bus_syntax, members, project_aliases}, instances::reference_unit};
pub(crate) use checks::root_sheet;
/// Where KiCad keeps its settings.
pub(crate) fn kicad_settings() -> Option<std::path::PathBuf> {
    checks::home().map(|h| h.0)
}
pub use checks::{
    Check, Report, add_project_exclusion_json, add_project_exclusion_value, build_exclusion_entry,
};

#[test]
fn document_can_move_from_worker_to_ui() {
    fn assert_send<T: Send>() {}
    assert_send::<Document>();
}

#[test]
fn ipc_history_cannot_fall_back_to_person() {
    assert_eq!(Actor::Person.blood_id(), "");
    for invalid in ["", " ", "agent\0power", "\n", " agent-rf"] {
        assert!(Actor::agent(invalid).is_err());
    }
    for id in ["agent-power", "agent-rf", "human", "機器"] {
        assert_eq!(Actor::agent(id).unwrap().blood_id(), id);
    }
}

fn decode_snapshot(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("Blood returned an empty document".into());
    }
    String::from_utf8(bytes)
        .map_err(|e| format!("Invalid Blood document encoding: {}", e.utf8_error()))
}

#[test]
fn live_snapshot_preserves_utf8_and_line_endings() {
    let input = "; Ω  元件\r\n(kicad_pcb)\r\n";
    assert_eq!(decode_snapshot(input.as_bytes().to_vec()).unwrap(), input);
    assert!(decode_snapshot(vec![]).is_err());
    assert!(decode_snapshot(vec![0xff]).is_err());
}

#[cfg(unix)]
#[test]
fn a_sheet_name_is_followed_as_older_engines_read_it() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    let names = |name: &str| sheet_files(dir, name).iter().map(|f| f.strip_prefix(dir).unwrap().to_str().unwrap().to_owned()).collect::<Vec<_>>();
    assert_eq!(names(" a b.kicad_sch "), [" a b.kicad_sch ", "a b.kicad_sch"]);
    assert_eq!(names("sub\\a.kicad_sch"), ["sub/a.kicad_sch", "sub\\a.kicad_sch"]);
    assert_eq!(names("a.kicad_sch"), ["a.kicad_sch"]);
    assert!(names("").is_empty());
}

#[cfg(test)]
#[path = "engine/scaling_tests.rs"]
mod scaling_tests;
#[cfg(test)]
#[path = "engine/views_tests.rs"]
mod views_tests;
