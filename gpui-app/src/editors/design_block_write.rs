//! Write operations for KiCad Design Blocks (Step 1b: properties edit, rename, safe delete).
//!
//! Design rules:
//! - For same-folder renames (including non-ASCII case changes on Windows/macOS and Unicode NFC/NFD
//!   on macOS) and renames to a non-existent target, rename the folder in place and then rename only
//!   the known files inside, rolling back on any failure. All subfolders, symlinks, and unknown
//!   files move along untouched.
//! - Only copy when overwriting a different existing block: name colliding files in the confirmation
//!   error, preserve the target's unknown files under a free `.existing` name, copy recursively
//!   preserving subfolders/entries (never silently dropping `read_dir` errors), write metadata last,
//!   and delete ONLY what was copied and verified before `remove_dir`.
//! - Keep existing file permissions and leave new files to the system umask (deliberate difference
//!   from 17.4, which leaves `.kicad_sch`/`.kicad_pcb` `0600` from its temp file).
//! - Preserve unknown JSON keys after `fields` (deliberate difference from 17.4).
//! - Refuse symlinked `.kicad_block` folders for edit, rename, and delete.
//! - Require explicit confirmation + non-clobbering `.json.bak` backup before replacing unreadable JSON.
//! - Detect external changes via `BlockStamp` (including directory entries) before saving.

use super::design_block_io::{BLOCK_EXT, DesignBlockEntry, load_block_entry};
use serde_json::Value as JsonValue;
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::SystemTime,
};

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

const WINDOWS_RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Validate a design block name so it can never escape a library folder or fail on Windows/macOS/Linux.
pub fn validate_block_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.trim().is_empty() {
        return Err("Design block name cannot be empty.".into());
    }
    if name == "." || name == ".." {
        return Err(format!("Invalid design block name '{name}'."));
    }
    if name.starts_with(' ') || name.ends_with(' ') || name.ends_with('.') {
        return Err(format!(
            "Design block name '{name}' cannot start or end with a space or end with a dot."
        ));
    }
    for ch in name.chars() {
        if ch.is_control() || matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
            return Err(format!(
                "Design block name '{name}' contains forbidden character {ch:?}."
            ));
        }
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        return Err(format!(
            "Design block name '{name}' uses a reserved Windows device name."
        ));
    }
    Ok(())
}

/// Validate design block fields: reject duplicate field names and reject values with an empty name.
/// Rows where both name and value are empty are ignored.
pub fn validate_fields(fields: &[(String, String)]) -> Result<Vec<(String, String)>, String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::with_capacity(fields.len());
    for (k, v) in fields {
        let k_trim = k.trim();
        if k_trim.is_empty() {
            if !v.trim().is_empty() {
                return Err(format!(
                    "Field with value '{v}' has no name. Enter a field name or remove the row."
                ));
            }
            continue;
        }
        if !seen.insert(k.as_str()) {
            return Err(format!(
                "Duplicate field name '{k}'. Each field must have a unique name."
            ));
        }
        out.push((k.clone(), v.clone()));
    }
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct FileStamp {
    len: u64,
    mtime: Option<SystemTime>,
}

impl FileStamp {
    fn of(path: &Path) -> Option<Self> {
        let m = fs::metadata(path).ok()?;
        if !m.is_file() {
            return None;
        }
        Some(Self {
            len: m.len(),
            mtime: m.modified().ok(),
        })
    }
}

/// Snapshot of a block's on-disk state captured from the same fresh read when the Properties dialog opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlockStamp {
    dir_exists: bool,
    metadata_bytes: Option<Vec<u8>>,
    metadata_stamp: Option<FileStamp>,
    sch_stamp: Option<FileStamp>,
    pcb_stamp: Option<FileStamp>,
    dir_entries: Vec<(OsString, bool, Option<FileStamp>)>,
}

impl BlockStamp {
    pub fn capture(entry: &DesignBlockEntry) -> Self {
        let dir_exists = entry.dir.is_dir();
        let metadata_bytes = fs::read(&entry.metadata_path).ok();
        let metadata_stamp = FileStamp::of(&entry.metadata_path);
        let sch_path = entry.dir.join(format!("{}.kicad_sch", entry.name));
        let pcb_path = entry.dir.join(format!("{}.kicad_pcb", entry.name));
        let mut dir_entries = Vec::new();
        if let Ok(rd) = fs::read_dir(&entry.dir) {
            for item in rd.flatten() {
                let is_dir = item.file_type().map(|t| t.is_dir()).unwrap_or(false);
                let stamp = if is_dir { None } else { FileStamp::of(&item.path()) };
                dir_entries.push((item.file_name(), is_dir, stamp));
            }
            dir_entries.sort_by(|a, b| a.0.cmp(&b.0));
        }
        Self {
            dir_exists,
            metadata_bytes,
            metadata_stamp,
            sch_stamp: FileStamp::of(&sch_path),
            pcb_stamp: FileStamp::of(&pcb_path),
            dir_entries,
        }
    }

    pub fn matches(&self, entry: &DesignBlockEntry) -> bool {
        Self::capture(entry) == *self
    }
}

/// Read a block fresh from disk and verify via before/after stamps that nothing changed on disk
/// during the read. Retries up to 5 times if another program is actively writing; returns an error
/// if the block keeps changing.
pub fn load_fresh_with_stamp(entry: &DesignBlockEntry) -> Result<(DesignBlockEntry, BlockStamp), String> {
    load_fresh_with_stamp_with_hook(entry, |_| {})
}

pub fn load_fresh_with_stamp_with_hook<F>(
    entry: &DesignBlockEntry,
    mut between_hook: F,
) -> Result<(DesignBlockEntry, BlockStamp), String>
where
    F: FnMut(usize),
{
    for attempt in 0..5 {
        let before = BlockStamp::capture(entry);
        let symlinked = is_symlink_path(&entry.dir);
        let fresh = load_block_entry(&entry.lib_name, &entry.name, entry.dir.clone(), symlinked);
        between_hook(attempt);
        let after = BlockStamp::capture(&fresh);
        if before == after {
            return Ok((fresh, after));
        }
    }
    Err(format!(
        "Design block '{}' changed on disk while reading it. Try opening Properties again.",
        entry.lib_id()
    ))
}

#[derive(Clone, Debug)]
pub struct EditBlockRequest {
    pub new_name: String,
    pub description: String,
    pub keywords: String,
    pub fields: Vec<(String, String)>,
    pub allow_overwrite: bool,
    pub replace_damaged: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditBlockOutcome {
    pub final_name: String,
    pub final_dir: PathBuf,
    pub renamed: bool,
    pub backup_path: Option<PathBuf>,
    pub written_files: Vec<PathBuf>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    InvalidName(String),
    InvalidFields(String),
    SymlinkRefused(String),
    ExternalConflict(String),
    NeedsDamagedConfirm(String),
    TargetExists(String),
    Io {
        message: String,
        written_files: Vec<PathBuf>,
    },
}

impl WriteError {
    pub fn message(&self) -> String {
        match self {
            Self::InvalidName(m)
            | Self::InvalidFields(m)
            | Self::SymlinkRefused(m)
            | Self::ExternalConflict(m)
            | Self::NeedsDamagedConfirm(m)
            | Self::TargetExists(m) => m.clone(),
            Self::Io {
                message,
                written_files,
            } => {
                if written_files.is_empty() {
                    message.clone()
                } else {
                    let list = written_files
                        .iter()
                        .map(|p| p.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{message} (already written: {list})")
                }
            }
        }
    }
}

/// Format `<Name>.json` matching KiCad 17.4's `nlohmann::ordered_json::dump(0)` byte for byte:
/// three known keys in order, no indentation, one entry per line, `"fields": {}` when empty,
/// no trailing newline; unknown top-level keys preserved after `fields`.
pub fn format_design_block_json(
    entry: &DesignBlockEntry,
    description: &str,
    keywords: &str,
    fields: &[(String, String)],
) -> Result<String, String> {
    let mut lines: Vec<String> = Vec::new();

    // Description: preserve non-string raw value if user didn't replace it with text.
    let desc_val = if description.is_empty() && entry.description.is_empty() {
        entry
            .raw_description
            .clone()
            .unwrap_or_else(|| JsonValue::String(String::new()))
    } else {
        JsonValue::String(description.to_string())
    };
    lines.push(format!(
        "\"description\": {}",
        serde_json::to_string(&desc_val).map_err(|e| e.to_string())?
    ));

    // Keywords: preserve non-string raw value if user didn't replace it with text.
    let kw_val = if keywords.is_empty() && entry.keywords.is_empty() {
        entry
            .raw_keywords
            .clone()
            .unwrap_or_else(|| JsonValue::String(String::new()))
    } else {
        JsonValue::String(keywords.to_string())
    };
    lines.push(format!(
        "\"keywords\": {}",
        serde_json::to_string(&kw_val).map_err(|e| e.to_string())?
    ));

    // Fields: preserve original non-string JSON values when the display text was not edited.
    let orig_display: std::collections::HashMap<&str, &str> = entry
        .fields
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    if fields.is_empty() {
        lines.push("\"fields\": {}".to_string());
    } else {
        let mut flines = Vec::with_capacity(fields.len());
        for (k, v) in fields {
            let val = if orig_display.get(k.as_str()).copied() == Some(v.as_str()) {
                entry
                    .raw_fields
                    .get(k)
                    .cloned()
                    .unwrap_or_else(|| JsonValue::String(v.clone()))
            } else {
                JsonValue::String(v.clone())
            };
            flines.push(format!(
                "{}: {}",
                serde_json::to_string(k).map_err(|e| e.to_string())?,
                serde_json::to_string(&val).map_err(|e| e.to_string())?
            ));
        }
        lines.push(format!("\"fields\": {{\n{}\n}}", flines.join(",\n")));
    }

    // Unknown top-level keys preserved after `fields` (never duplicating description/keywords/fields).
    for (k, v) in &entry.extra_json {
        if matches!(k.as_str(), "description" | "keywords" | "fields") {
            continue;
        }
        lines.push(format!(
            "{}: {}",
            serde_json::to_string(k).map_err(|e| e.to_string())?,
            serde_json::to_string(v).map_err(|e| e.to_string())?
        ));
    }

    Ok(format!("{{\n{}\n}}", lines.join(",\n")))
}

fn is_symlink_path(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

/// True when `a` and `b` refer to the exact same directory on disk (handles case-insensitive
/// filesystems for both ASCII and non-ASCII like `Über`/`über`, and macOS APFS NFC/NFD Unicode
/// normalization like `Café`).
pub fn same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(ma), Ok(mb)) = (fs::symlink_metadata(a), fs::symlink_metadata(b)) {
            return ma.dev() == mb.dev() && ma.ino() == mb.ino();
        }
        false
    }
    #[cfg(not(unix))]
    {
        match (fs::canonicalize(a), fs::canonicalize(b)) {
            (Ok(ca), Ok(cb)) => ca == cb,
            _ => false,
        }
    }
}

fn verify_contained_real_block(lib_dir: &Path, entry: &DesignBlockEntry) -> Result<PathBuf, WriteError> {
    if entry.symlinked || is_symlink_path(&entry.dir) {
        return Err(WriteError::SymlinkRefused(format!(
            "Cannot modify or delete linked (symlinked) design block '{}'.",
            entry.lib_id()
        )));
    }
    validate_block_name(&entry.name).map_err(WriteError::InvalidName)?;
    let canon_lib = fs::canonicalize(lib_dir).map_err(|e| WriteError::Io {
        message: format!("Cannot resolve library folder '{}': {e}", lib_dir.display()),
        written_files: Vec::new(),
    })?;
    let expected_fname = format!("{}.{BLOCK_EXT}", entry.name);
    let actual_fname = entry
        .dir
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if actual_fname != expected_fname {
        return Err(WriteError::InvalidName(format!(
            "Block folder '{}' does not match expected '{expected_fname}'.",
            entry.dir.display()
        )));
    }
    let parent = entry
        .dir
        .parent()
        .ok_or_else(|| WriteError::InvalidName("Block folder has no parent.".into()))?;
    let canon_parent = fs::canonicalize(parent).map_err(|e| WriteError::Io {
        message: format!("Cannot resolve block parent folder: {e}"),
        written_files: Vec::new(),
    })?;
    if canon_parent != canon_lib {
        return Err(WriteError::InvalidName(format!(
            "Refusing to touch '{}' outside library '{}'.",
            entry.dir.display(),
            canon_lib.display()
        )));
    }
    if !entry.dir.is_dir() {
        return Err(WriteError::Io {
            message: format!("Design block folder '{}' no longer exists.", entry.dir.display()),
            written_files: Vec::new(),
        });
    }
    Ok(canon_lib)
}

/// Write `bytes` to a sibling temp file, flush & sync, preserve existing target permissions (or
/// leave new files to the system umask), then rename atomically onto `target`.
pub fn write_file_atomic(target: &Path, bytes: &[u8]) -> Result<(), String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("Target '{}' has no parent folder.", target.display()))?;
    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("block");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{fname}.tmp.{}.{seq}", std::process::id()));

    let existing_perms = fs::metadata(target).ok().map(|m| m.permissions());

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("Cannot write '{}': {e}", target.display()))?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Cannot flush '{}': {e}", target.display()));
    }
    drop(file);

    if let Some(perms) = existing_perms {
        let _ = fs::set_permissions(&tmp, perms);
    }

    if let Err(e) = fs::rename(&tmp, target) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Cannot replace '{}': {e}", target.display()));
    }
    Ok(())
}

fn next_free_suffix_path(base_path: &Path, suffix: &str) -> PathBuf {
    let mut base = base_path.as_os_str().to_os_string();
    base.push(suffix);
    let first = PathBuf::from(&base);
    if !first.exists() && !is_symlink_path(&first) {
        return first;
    }
    for i in 1u64..10000 {
        let mut cand = base.clone();
        cand.push(format!(".{i}"));
        let p = PathBuf::from(cand);
        if !p.exists() && !is_symlink_path(&p) {
            return p;
        }
    }
    let mut fallback = base;
    fallback.push(format!(".{}", std::process::id()));
    PathBuf::from(fallback)
}

fn next_backup_path(target_json: &Path) -> PathBuf {
    next_free_suffix_path(target_json, ".bak")
}

fn copy_file_atomic_verified(src: &Path, dst: &Path) -> Result<(), String> {
    let data = fs::read(src).map_err(|e| format!("Cannot read '{}': {e}", src.display()))?;
    let expected_len = data.len() as u64;
    let src_perms = fs::metadata(src).ok().map(|m| m.permissions());
    write_file_atomic(dst, &data)?;
    if let Some(perms) = src_perms {
        let _ = fs::set_permissions(dst, perms);
    }
    let actual_len = fs::metadata(dst)
        .map_err(|e| format!("Cannot verify '{}': {e}", dst.display()))?
        .len();
    if actual_len != expected_len {
        return Err(format!(
            "Verification failed for '{}': expected {expected_len} bytes, got {actual_len}.",
            dst.display()
        ));
    }
    Ok(())
}

fn rename_via_temp_if_same(src: &Path, dst: &Path) -> Result<(), String> {
    if !src.exists() && !is_symlink_path(src) {
        return Ok(());
    }
    if src == dst {
        return Ok(());
    }
    if same_dir(src, dst) {
        let parent = src.parent().ok_or("No parent folder")?;
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".bp_case_tmp.{}.{seq}", std::process::id()));
        fs::rename(src, &tmp)
            .map_err(|e| format!("Cannot rename '{}' (file may be in use): {e}", src.display()))?;
        if let Err(e) = fs::rename(&tmp, dst) {
            let _ = fs::rename(&tmp, src);
            return Err(format!("Cannot rename '{}' to '{}': {e}", src.display(), dst.display()));
        }
        return Ok(());
    }
    fs::rename(src, dst)
        .map_err(|e| format!("Cannot rename '{}' to '{}': {e}", src.display(), dst.display()))
}

/// Undo a stack of `(original_path, current_path)` renames in reverse order.
/// Returns a list of any rollback failures describing exact current locations.
fn rollback_renames(done: &[(PathBuf, PathBuf)]) -> Vec<String> {
    let mut stuck = Vec::new();
    for (orig, curr) in done.iter().rev() {
        if let Err(e) = rename_via_temp_if_same(curr, orig) {
            stuck.push(format!(
                "'{}' stayed at '{}' (rollback failed: {e})",
                orig.display(),
                curr.display()
            ));
        }
    }
    stuck
}

/// Rename a block folder in place (no copy) and rename its known files inside, rolling back all
/// renames and removing any files created by this run on failure. Works for both non-existent
/// target and same-folder (case/Unicode) rename.
fn rename_in_place<F>(
    canon_lib: &Path,
    entry: &DesignBlockEntry,
    new_name: &str,
    json_text: &str,
    via_temp_dir: bool,
    on_step: &mut F,
) -> Result<EditBlockOutcome, WriteError>
where
    F: FnMut(&str) -> Result<(), String>,
{
    let target_dir = canon_lib.join(format!("{new_name}.{BLOCK_EXT}"));
    let mut done_renames: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut created_files: Vec<PathBuf> = Vec::new();
    let mut written_files: Vec<PathBuf> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut backup_path: Option<PathBuf> = None;

    let fail_with_rollback = |err: String,
                              done: &[(PathBuf, PathBuf)],
                              created: &[PathBuf],
                              written: &[PathBuf]| {
        let mut stuck = Vec::new();
        for f in created.iter().rev() {
            if f.exists() || is_symlink_path(f) {
                if let Err(e) = fs::remove_file(f) {
                    stuck.push(format!(
                        "could not remove temporary backup '{}': {e}",
                        f.display()
                    ));
                }
            }
        }
        stuck.extend(rollback_renames(done));
        if stuck.is_empty() {
            WriteError::Io {
                message: format!("{err} (rolled back; nothing was changed)"),
                written_files: Vec::new(),
            }
        } else {
            let still_present: Vec<PathBuf> = written
                .iter()
                .filter(|p| p.exists() || is_symlink_path(p))
                .cloned()
                .collect();
            WriteError::Io {
                message: format!("{err}; rollback incomplete: {}", stuck.join("; ")),
                written_files: still_present,
            }
        }
    };

    // 1. Rename the folder itself (all subfolders, unknown files, symlinks move along untouched).
    if via_temp_dir {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_dir = canon_lib.join(format!(
            ".{}.{BLOCK_EXT}.case_tmp.{}.{seq}",
            entry.name,
            std::process::id()
        ));
        if let Err(e) = on_step("rename_dir_tmp") {
            return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
        }
        fs::rename(&entry.dir, &tmp_dir).map_err(|e| {
            fail_with_rollback(
                format!(
                    "Cannot rename '{}' (a file inside may be in use or library is read-only): {e}",
                    entry.dir.display()
                ),
                &done_renames,
                &created_files,
                &written_files,
            )
        })?;
        done_renames.push((entry.dir.clone(), tmp_dir.clone()));

        if let Err(e) = on_step("rename_dir_final") {
            return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
        }
        if let Err(e) = fs::rename(&tmp_dir, &target_dir) {
            return Err(fail_with_rollback(
                format!("Cannot finish renaming folder to '{}': {e}", target_dir.display()),
                &done_renames,
                &created_files,
                &written_files,
            ));
        }
        done_renames.pop();
        done_renames.push((entry.dir.clone(), target_dir.clone()));
    } else {
        if let Err(e) = on_step("rename_dir") {
            return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
        }
        fs::rename(&entry.dir, &target_dir).map_err(|e| {
            fail_with_rollback(
                format!(
                    "Cannot rename '{}' to '{}' (library may be read-only): {e}",
                    entry.dir.display(),
                    target_dir.display()
                ),
                &done_renames,
                &created_files,
                &written_files,
            )
        })?;
        done_renames.push((entry.dir.clone(), target_dir.clone()));
    }

    // 1b. Before touching known files, preserve any pre-existing unknown files inside the block
    // that happen to be named `<new_name>.kicad_sch`, `<new_name>.kicad_pcb`, or `<new_name>.json`
    // (skipping the block's own file during a case-only/Unicode rename via `same_dir`).
    for ext in ["kicad_sch", "kicad_pcb", "json"] {
        let old_f = target_dir.join(format!("{}.{ext}", entry.name));
        let new_f = target_dir.join(format!("{new_name}.{ext}"));
        let new_exists = new_f.exists() || is_symlink_path(&new_f);
        let is_own_file = (old_f.exists() || is_symlink_path(&old_f)) && same_dir(&old_f, &new_f);
        if new_exists && !is_own_file {
            let saved = next_free_suffix_path(&new_f, ".existing");
            if let Err(e) = on_step(&format!("preserve_collision:{ext}")) {
                return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
            }
            if let Err(e) = fs::rename(&new_f, &saved) {
                return Err(fail_with_rollback(
                    format!(
                        "Cannot preserve colliding file '{}' as '{}': {e}",
                        new_f.display(),
                        saved.display()
                    ),
                    &done_renames,
                    &created_files,
                    &written_files,
                ));
            }
            done_renames.push((new_f, saved.clone()));
            written_files.push(saved);
        }
    }

    // 2. Rename known schematic & board halves inside the moved folder.
    for (ext, step) in [("kicad_sch", "rename_sch"), ("kicad_pcb", "rename_pcb")] {
        let old_f = target_dir.join(format!("{}.{ext}", entry.name));
        let new_f = target_dir.join(format!("{new_name}.{ext}"));
        if old_f.exists() {
            if let Err(e) = on_step(step) {
                return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
            }
            if let Err(e) = rename_via_temp_if_same(&old_f, &new_f) {
                return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
            }
            done_renames.push((old_f, new_f.clone()));
            written_files.push(new_f);
        }
    }

    // 3. Handle damaged metadata backup + write new metadata LAST.
    let old_json = target_dir.join(format!("{}.json", entry.name));
    let new_json = target_dir.join(format!("{new_name}.json"));
    if old_json.exists() && entry.metadata_error.is_some() {
        let bak = next_backup_path(&new_json);
        if let Err(e) = on_step("backup_damaged") {
            return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
        }
        if let Err(e) = copy_file_atomic_verified(&old_json, &bak) {
            return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
        }
        created_files.push(bak.clone());
        written_files.push(bak.clone());
        backup_path = Some(bak);
    }

    let old_json_same = old_json.exists() && same_dir(&old_json, &new_json);
    if old_json.exists() && old_json != new_json && old_json_same {
        // Case-insensitive FS: rename old json to new casing first so writing new_json preserves permissions & casing.
        if let Err(e) = rename_via_temp_if_same(&old_json, &new_json) {
            return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
        }
        done_renames.push((old_json.clone(), new_json.clone()));
    }

    if let Err(e) = on_step("write_metadata") {
        return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
    }
    if let Err(e) = write_file_atomic(&new_json, json_text.as_bytes()) {
        return Err(fail_with_rollback(e, &done_renames, &created_files, &written_files));
    }
    written_files.push(new_json.clone());

    // Remove the old JSON file if it is a distinct file on a case-sensitive filesystem.
    if old_json.exists() && !same_dir(&old_json, &new_json) {
        if let Err(e) = fs::remove_file(&old_json) {
            warnings.push(format!(
                "Could not remove old metadata file '{}': {e}",
                old_json.display()
            ));
        }
    }

    Ok(EditBlockOutcome {
        final_name: new_name.to_string(),
        final_dir: target_dir,
        renamed: true,
        backup_path,
        written_files,
        warnings,
    })
}

/// Collect colliding filenames between `src_dir` and `dst_dir` so the overwrite confirmation
/// tells the user exactly which files in `dst_dir` will be replaced or moved to `.existing`.
fn list_overwrite_collisions(
    entry: &DesignBlockEntry,
    dst_dir: &Path,
    dst_name: &str,
) -> Vec<String> {
    let mut hits = Vec::new();
    for (ext, src_has, label) in [
        ("kicad_sch", entry.has_schematic(), "schematic"),
        ("kicad_pcb", entry.has_board(), "board"),
    ] {
        let dst_f = dst_dir.join(format!("{dst_name}.{ext}"));
        if dst_f.exists() {
            if src_has {
                hits.push(format!("{dst_name}.{ext}"));
            } else {
                hits.push(format!(
                    "{dst_name}.{ext} (moved to .existing; source has no {label})"
                ));
            }
        }
    }
    let dst_json = dst_dir.join(format!("{dst_name}.json"));
    if dst_json.exists() {
        hits.push(format!("{dst_name}.json"));
    }
    let old_known = [
        OsString::from(format!("{}.kicad_sch", entry.name)),
        OsString::from(format!("{}.kicad_pcb", entry.name)),
        OsString::from(format!("{}.json", entry.name)),
    ];
    let reserved_lower: Vec<String> = ["kicad_sch", "kicad_pcb", "json"]
        .iter()
        .map(|ext| format!("{dst_name}.{ext}").to_lowercase())
        .collect();
    if let Ok(rd) = fs::read_dir(&entry.dir) {
        for item in rd.flatten() {
            let fname = item.file_name();
            if old_known.contains(&fname) {
                continue;
            }
            let lossy = fname.to_string_lossy();
            if reserved_lower.iter().any(|r| r == &lossy.to_lowercase()) {
                hits.push(format!("{lossy} from {} (kept as .existing)", entry.name));
            } else if dst_dir.join(&fname).exists() || is_symlink_path(&dst_dir.join(&fname)) {
                hits.push(format!("{lossy} (target copy kept as .existing)"));
            }
        }
    }
    hits.sort();
    hits
}

/// Recursively copy `src` into `dst` (preserving subdirectories, files, symlinks, and non-UTF-8
/// filenames), preserving any existing target unknown entry under a free `.existing` name before
/// copying. Unknown files in `src` whose name matches `reserved_target_lower` (Unicode lowercase)
/// are copied directly to a free `.existing` name so they are never overwritten by the block's
/// halves even on case-insensitive filesystems. Records every copied destination file in
/// `copied_extra_dests` so half writes can also detect NFC/NFD aliasing via `same_dir`.
fn copy_tree_preserving_target<F>(
    src_dir: &Path,
    dst_dir: &Path,
    skip_top_level: &[OsString],
    reserved_target_lower: &[String],
    on_step: &mut F,
    written_files: &mut Vec<PathBuf>,
    copied_extra_dests: &mut Vec<PathBuf>,
    copied_sources: &mut Vec<(PathBuf, bool)>, // (path, is_dir)
) -> Result<(), String>
where
    F: FnMut(&str) -> Result<(), String>,
{
    let rd = fs::read_dir(src_dir)
        .map_err(|e| format!("Cannot read '{}': {e}", src_dir.display()))?;
    let mut entries = Vec::new();
    for res in rd {
        let ent = res.map_err(|e| format!("Cannot list '{}': {e}", src_dir.display()))?;
        entries.push(ent);
    }
    entries.sort_by_key(|e| e.file_name());

    for ent in entries {
        let fname = ent.file_name();
        if skip_top_level.contains(&fname) {
            continue;
        }
        let src_p = ent.path();
        let raw_dst = dst_dir.join(&fname);
        let is_reserved = reserved_target_lower
            .iter()
            .any(|r| r == &fname.to_string_lossy().to_lowercase());
        let dst_p = if is_reserved {
            next_free_suffix_path(&raw_dst, ".existing")
        } else {
            raw_dst
        };
        let ft = ent
            .file_type()
            .map_err(|e| format!("Cannot inspect '{}': {e}", src_p.display()))?;

        if ft.is_symlink() {
            on_step(&format!("copy_extra:{}", fname.to_string_lossy()))?;
            if dst_p.exists() || is_symlink_path(&dst_p) {
                let saved = next_free_suffix_path(&dst_p, ".existing");
                fs::rename(&dst_p, &saved).map_err(|e| {
                    format!(
                        "Cannot preserve existing '{}' as '{}': {e}",
                        dst_p.display(),
                        saved.display()
                    )
                })?;
                written_files.push(saved);
            }
            let target = fs::read_link(&src_p)
                .map_err(|e| format!("Cannot read symlink '{}': {e}", src_p.display()))?;
            #[cfg(unix)]
            {
                std::os::unix::fs::symlink(&target, &dst_p)
                    .map_err(|e| format!("Cannot create symlink '{}': {e}", dst_p.display()))?;
            }
            #[cfg(not(unix))]
            {
                return Err(format!(
                    "Cannot copy symlink '{}' on this platform.",
                    src_p.display()
                ));
            }
            copied_extra_dests.push(dst_p.clone());
            written_files.push(dst_p);
            copied_sources.push((src_p, false));
        } else if ft.is_dir() {
            if dst_p.exists() && !dst_p.is_dir() {
                let saved = next_free_suffix_path(&dst_p, ".existing");
                fs::rename(&dst_p, &saved)
                    .map_err(|e| format!("Cannot preserve existing '{}': {e}", dst_p.display()))?;
                written_files.push(saved);
            }
            if !dst_p.exists() {
                fs::create_dir(&dst_p)
                    .map_err(|e| format!("Cannot create subfolder '{}': {e}", dst_p.display()))?;
            }
            copy_tree_preserving_target(
                &src_p,
                &dst_p,
                &[],
                &[],
                on_step,
                written_files,
                copied_extra_dests,
                copied_sources,
            )?;
            copied_sources.push((src_p, true));
        } else if ft.is_file() {
            on_step(&format!("copy_extra:{}", fname.to_string_lossy()))?;
            if dst_p.is_file() && !is_symlink_path(&dst_p) {
                // Skip redundant copy & duplicate .existing on retry when bytes already match.
                if let (Ok(sb), Ok(db)) = (fs::read(&src_p), fs::read(&dst_p)) {
                    if sb == db {
                        copied_extra_dests.push(dst_p);
                        copied_sources.push((src_p, false));
                        continue;
                    }
                }
            }
            if dst_p.exists() || is_symlink_path(&dst_p) {
                let saved = next_free_suffix_path(&dst_p, ".existing");
                fs::rename(&dst_p, &saved).map_err(|e| {
                    format!(
                        "Cannot preserve existing '{}' as '{}': {e}",
                        dst_p.display(),
                        saved.display()
                    )
                })?;
                written_files.push(saved);
            }
            copy_file_atomic_verified(&src_p, &dst_p)?;
            copied_extra_dests.push(dst_p.clone());
            written_files.push(dst_p);
            copied_sources.push((src_p, false));
        } else {
            return Err(format!(
                "Cannot copy unsupported filesystem entry '{}'.",
                src_p.display()
            ));
        }
    }
    Ok(())
}

/// If `target_path` aliases any file copied in step 4a (e.g. NFC/NFD normalization on APFS),
/// move that copied extra aside to a free `.existing` name before writing the block's own half.
fn preserve_aliased_extra(
    target_path: &Path,
    copied_extra_dests: &mut [PathBuf],
    written_files: &mut Vec<PathBuf>,
) -> Result<(), String> {
    for extra in copied_extra_dests.iter_mut() {
        if (extra.exists() || is_symlink_path(extra)) && same_dir(extra, target_path) {
            let saved = next_free_suffix_path(extra, ".existing");
            fs::rename(&*extra, &saved).map_err(|e| {
                format!(
                    "Cannot preserve aliased file '{}' as '{}': {e}",
                    extra.display(),
                    saved.display()
                )
            })?;
            *extra = saved.clone();
            written_files.push(saved);
        }
    }
    Ok(())
}

pub fn save_block_properties(
    lib_dir: &Path,
    entry: &DesignBlockEntry,
    req: &EditBlockRequest,
    stamp: &BlockStamp,
) -> Result<EditBlockOutcome, WriteError> {
    save_block_properties_with_hook(lib_dir, entry, req, stamp, |_| Ok(()))
}

/// Save edited properties and/or rename a design block, calling `on_step` before each write step
/// so tests can inject failures after any single step and verify error reporting & rollback.
pub fn save_block_properties_with_hook<F>(
    lib_dir: &Path,
    entry: &DesignBlockEntry,
    req: &EditBlockRequest,
    stamp: &BlockStamp,
    mut on_step: F,
) -> Result<EditBlockOutcome, WriteError>
where
    F: FnMut(&str) -> Result<(), String>,
{
    let canon_lib = verify_contained_real_block(lib_dir, entry)?;
    validate_block_name(&req.new_name).map_err(WriteError::InvalidName)?;
    let clean_fields = validate_fields(&req.fields).map_err(WriteError::InvalidFields)?;

    if !stamp.matches(entry) {
        return Err(WriteError::ExternalConflict(format!(
            "Design block '{}' was modified on disk by another program. Reload before saving.",
            entry.lib_id()
        )));
    }
    if entry.metadata_error.is_some() && !req.replace_damaged {
        return Err(WriteError::NeedsDamagedConfirm(format!(
            "The metadata file '{}' is unreadable. Confirm replacement to back it up as .json.bak and save.",
            entry.metadata_path.display()
        )));
    }

    let json_text =
        format_design_block_json(entry, &req.description, &req.keywords, &clean_fields).map_err(
            |m| WriteError::Io {
                message: m,
                written_files: Vec::new(),
            },
        )?;

    let mut written_files: Vec<PathBuf> = Vec::new();
    let mut backup_path: Option<PathBuf> = None;

    let io_err = |message: String, written: &Vec<PathBuf>| WriteError::Io {
        message,
        written_files: written.clone(),
    };

    // Case 1: Same exact name (metadata-only edit, never touch other files in the folder).
    if req.new_name == entry.name {
        if entry.metadata_error.is_some() && entry.metadata_path.exists() {
            let bak = next_backup_path(&entry.metadata_path);
            if let Err(e) = on_step("backup_damaged") {
                return Err(io_err(e, &written_files));
            }
            copy_file_atomic_verified(&entry.metadata_path, &bak)
                .map_err(|e| io_err(e, &written_files))?;
            written_files.push(bak.clone());
            backup_path = Some(bak);
        }
        if let Err(e) = on_step("write_metadata") {
            return Err(io_err(e, &written_files));
        }
        write_file_atomic(&entry.metadata_path, json_text.as_bytes())
            .map_err(|e| io_err(e, &written_files))?;
        written_files.push(entry.metadata_path.clone());
        return Ok(EditBlockOutcome {
            final_name: entry.name.clone(),
            final_dir: entry.dir.clone(),
            renamed: false,
            backup_path,
            written_files,
            warnings: Vec::new(),
        });
    }

    let target_dir = canon_lib.join(format!("{}.{BLOCK_EXT}", req.new_name));
    let target_exists = target_dir.exists() || is_symlink_path(&target_dir);

    // Case 2: Target does not exist -> rename in place (no copy; subfolders & unknown files move untouched).
    if !target_exists {
        return rename_in_place(&canon_lib, entry, &req.new_name, &json_text, false, &mut on_step);
    }

    // Case 3: Target exists AND is the SAME folder on disk (case-only ASCII/non-ASCII or macOS NFC/NFD)
    // -> 2-step rename in place (no copy; never copies onto itself or deletes itself).
    if same_dir(&entry.dir, &target_dir) {
        return rename_in_place(&canon_lib, entry, &req.new_name, &json_text, true, &mut on_step);
    }

    // Case 4: Target is a DIFFERENT existing block -> require explicit overwrite confirmation,
    // preserve target's unknown files (and any half the source lacks) under `.existing`, copy
    // recursively + verify, delete ONLY what was copied and verified, then `remove_dir`.
    if is_symlink_path(&target_dir) {
        return Err(WriteError::SymlinkRefused(format!(
            "Cannot overwrite linked (symlinked) design block '{}'.",
            req.new_name
        )));
    }
    if !req.allow_overwrite {
        let collisions = list_overwrite_collisions(entry, &target_dir, &req.new_name);
        let detail = if collisions.is_empty() {
            String::new()
        } else {
            format!(" Files affected: {}.", collisions.join(", "))
        };
        return Err(WriteError::TargetExists(format!(
            "Design block '{}' already exists in library '{}'.{detail}",
            req.new_name, entry.lib_name
        )));
    }

    let old_known = [
        OsString::from(format!("{}.kicad_sch", entry.name)),
        OsString::from(format!("{}.kicad_pcb", entry.name)),
        OsString::from(format!("{}.json", entry.name)),
    ];
    let reserved_target_lower = [
        format!("{}.kicad_sch", req.new_name).to_lowercase(),
        format!("{}.kicad_pcb", req.new_name).to_lowercase(),
        format!("{}.json", req.new_name).to_lowercase(),
    ];
    let mut copied_extra_dests: Vec<PathBuf> = Vec::new();
    let mut copied_sources: Vec<(PathBuf, bool)> = Vec::new();

    // 4a. Copy unknown files & subfolders recursively, preserving colliding target files under
    // `.existing` and placing any source unknown files matching `New.{kicad_sch,kicad_pcb,json}`
    // (ignoring Unicode case) directly under `.existing` so they are never overwritten by the
    // block's halves.
    copy_tree_preserving_target(
        &entry.dir,
        &target_dir,
        &old_known,
        &reserved_target_lower,
        &mut on_step,
        &mut written_files,
        &mut copied_extra_dests,
        &mut copied_sources,
    )
    .map_err(|e| io_err(e, &written_files))?;

    // 4b. Copy schematic and board halves one by one and verify. Also check `preserve_aliased_extra`
    // before each write to catch NFC/NFD aliasing on APFS. If the source lacks a half that the
    // target has, move the target's unreplaced half to `.existing` so we never leave a mixed block.
    let dst_sch = target_dir.join(format!("{}.kicad_sch", req.new_name));
    if let Some(src_sch) = &entry.schematic {
        if let Err(e) = on_step("copy_sch") {
            return Err(io_err(e, &written_files));
        }
        preserve_aliased_extra(&dst_sch, &mut copied_extra_dests, &mut written_files)
            .map_err(|e| io_err(e, &written_files))?;
        copy_file_atomic_verified(src_sch, &dst_sch).map_err(|e| io_err(e, &written_files))?;
        written_files.push(dst_sch);
        copied_sources.push((src_sch.clone(), false));
    } else if dst_sch.exists() || is_symlink_path(&dst_sch) {
        if let Err(e) = on_step("preserve_missing_sch") {
            return Err(io_err(e, &written_files));
        }
        let saved = next_free_suffix_path(&dst_sch, ".existing");
        fs::rename(&dst_sch, &saved)
            .map_err(|e| io_err(format!("Cannot move unreplaced schematic '{}': {e}", dst_sch.display()), &written_files))?;
        written_files.push(saved);
    }

    let dst_pcb = target_dir.join(format!("{}.kicad_pcb", req.new_name));
    if let Some(src_pcb) = &entry.board {
        if let Err(e) = on_step("copy_pcb") {
            return Err(io_err(e, &written_files));
        }
        preserve_aliased_extra(&dst_pcb, &mut copied_extra_dests, &mut written_files)
            .map_err(|e| io_err(e, &written_files))?;
        copy_file_atomic_verified(src_pcb, &dst_pcb).map_err(|e| io_err(e, &written_files))?;
        written_files.push(dst_pcb);
        copied_sources.push((src_pcb.clone(), false));
    } else if dst_pcb.exists() || is_symlink_path(&dst_pcb) {
        if let Err(e) = on_step("preserve_missing_pcb") {
            return Err(io_err(e, &written_files));
        }
        let saved = next_free_suffix_path(&dst_pcb, ".existing");
        fs::rename(&dst_pcb, &saved)
            .map_err(|e| io_err(format!("Cannot move unreplaced board '{}': {e}", dst_pcb.display()), &written_files))?;
        written_files.push(saved);
    }

    // 4c. Back up damaged metadata if needed, then write new metadata LAST.
    let dst_json = target_dir.join(format!("{}.json", req.new_name));
    if entry.metadata_error.is_some() && entry.metadata_path.exists() {
        let bak = next_backup_path(&dst_json);
        if let Err(e) = on_step("backup_damaged") {
            return Err(io_err(e, &written_files));
        }
        copy_file_atomic_verified(&entry.metadata_path, &bak)
            .map_err(|e| io_err(e, &written_files))?;
        written_files.push(bak.clone());
        backup_path = Some(bak);
    }
    if let Err(e) = on_step("write_metadata") {
        return Err(io_err(e, &written_files));
    }
    preserve_aliased_extra(&dst_json, &mut copied_extra_dests, &mut written_files)
        .map_err(|e| io_err(e, &written_files))?;
    write_file_atomic(&dst_json, json_text.as_bytes()).map_err(|e| io_err(e, &written_files))?;
    written_files.push(dst_json);
    if entry.metadata_path.exists() {
        copied_sources.push((entry.metadata_path.clone(), false));
    }

    // 4d. Delete ONLY the exact source entries that were copied & verified, then `remove_dir`.
    if let Err(e) = on_step("remove_old_dir") {
        return Err(io_err(e, &written_files));
    }
    for (src_p, is_dir) in &copied_sources {
        if *is_dir {
            fs::remove_dir(src_p).map_err(|e| {
                io_err(
                    format!(
                        "Old subfolder '{}' still has uncopied entries and was left in place: {e}",
                        src_p.display()
                    ),
                    &written_files,
                )
            })?;
        } else if src_p.exists() || is_symlink_path(src_p) {
            fs::remove_file(src_p).map_err(|e| {
                io_err(
                    format!("Cannot remove copied source '{}': {e}", src_p.display()),
                    &written_files,
                )
            })?;
        }
    }
    fs::remove_dir(&entry.dir).map_err(|e| {
        io_err(
            format!(
                "Old folder '{}' was not empty after removing copied files and was left in place: {e}",
                entry.dir.display()
            ),
            &written_files,
        )
    })?;

    Ok(EditBlockOutcome {
        final_name: req.new_name.clone(),
        final_dir: target_dir,
        renamed: true,
        backup_path,
        written_files,
        warnings: Vec::new(),
    })
}

fn remove_block_dir_checked(dir: &Path) -> Result<(), String> {
    if is_symlink_path(dir) {
        return Err(format!("Refusing to delete symlink '{}'.", dir.display()));
    }
    let rd = fs::read_dir(dir).map_err(|e| format!("Cannot read '{}': {e}", dir.display()))?;
    for res in rd {
        let item = res.map_err(|e| format!("Cannot list '{}': {e}", dir.display()))?;
        let p = item.path();
        if is_symlink_path(&p) || p.is_file() {
            fs::remove_file(&p)
                .map_err(|e| format!("Cannot remove '{}' (file may be in use): {e}", p.display()))?;
        } else if p.is_dir() {
            fs::remove_dir_all(&p)
                .map_err(|e| format!("Cannot remove subfolder '{}': {e}", p.display()))?;
        }
    }
    fs::remove_dir(dir).map_err(|e| format!("Cannot remove folder '{}': {e}", dir.display()))
}

/// Safely delete a verified real `.kicad_block` folder directly inside `lib_dir`.
/// Refuses symlinks, path escapes, and read-only libraries.
pub fn delete_block(lib_dir: &Path, entry: &DesignBlockEntry) -> Result<(), WriteError> {
    let _canon_lib = verify_contained_real_block(lib_dir, entry)?;
    remove_block_dir_checked(&entry.dir).map_err(|message| WriteError::Io {
        message,
        written_files: Vec::new(),
    })
}

/// Reload a single block entry from disk (used by the Properties dialog "Reload" action on conflict).
pub fn reload_block_entry(entry: &DesignBlockEntry) -> DesignBlockEntry {
    let symlinked = is_symlink_path(&entry.dir);
    load_block_entry(&entry.lib_name, &entry.name, entry.dir.clone(), symlinked)
}

/// Fault-injection hook for Step 3a/3b schematic design block writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveBlockFault {
    WriteSch,
    WriteJson,
}

#[derive(Clone, Debug, Default)]
pub struct SaveSchBlockRequest {
    pub lib_dir: PathBuf,
    pub lib_name: String,
    pub name: String,
    pub description: String,
    pub keywords: String,
    pub fields: Vec<(String, String)>,
    pub schematic_text: String,
    pub is_update: bool,
    pub allow_overwrite: bool,
    pub replace_damaged: bool,
    pub expected_stamp: Option<BlockStamp>,
    /// True for Selection / Update-from-Selection when `(sheet ...)` items came from inside a group
    /// (C1d). False for Save Sheet / Update from Sheet (matches KiCad 17.4).
    pub allow_nested_sheets: bool,
    /// Pre-write verification targets: `(sheetfile_in_block, expected_resolved_target_path)`.
    /// Plain relative entries (existing or missing) and absolute entries MUST resolve from
    /// `<block_dir>/<block_name>.kicad_sch` to the same file before anything is written to disk;
    /// a `${VAR}` entry whose expanded value is relative is checked from the source sheet's folder
    /// (where it resolves on placement), not from the block's folder.
    pub expected_subsheet_targets: Vec<(String, PathBuf)>,
    /// Ancestor schematic paths from the source project, used to resolve `${VAR}` text variables
    /// during pre-write verification.
    pub ancestor_files: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveSchBlockOutcome {
    pub final_name: String,
    pub final_dir: PathBuf,
    pub sch_path: PathBuf,
    pub json_path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub warnings: Vec<String>,
}

/// Find an existing `<name>.kicad_block` folder inside `lib_dir`, preferring an exact name match
/// and then a case-insensitive directory scan (preserving the real on-disk spelling).
pub fn find_existing_block_dir(lib_dir: &Path, name: &str) -> Option<(String, PathBuf)> {
    let want_folder = format!("{name}.{BLOCK_EXT}");
    let want_lower = want_folder.to_lowercase();
    if let Ok(entries) = fs::read_dir(lib_dir) {
        let mut exact: Option<(String, PathBuf)> = None;
        let mut ci_matches: Vec<(String, PathBuf)> = Vec::new();
        for e in entries.flatten() {
            let fname = e.file_name();
            let s = fname.to_string_lossy();
            let is_dir = fs::metadata(e.path()).map(|m| m.is_dir()).unwrap_or(false)
                || is_symlink_path(&e.path());
            if !is_dir {
                continue;
            }
            if s == want_folder {
                exact = Some((name.to_string(), e.path()));
                break;
            }
            if s.to_lowercase() == want_lower {
                let stem = s
                    .len()
                    .checked_sub(BLOCK_EXT.len() + 1)
                    .map(|i| s[..i].to_string())
                    .unwrap_or_else(|| name.to_string());
                ci_matches.push((stem, e.path()));
            }
        }
        if let Some(found) = exact {
            return Some(found);
        }
        ci_matches.sort_by(|a, b| a.0.cmp(&b.0));
        if let Some(found) = ci_matches.into_iter().next() {
            return Some(found);
        }
    }
    let direct = lib_dir.join(&want_folder);
    if direct.exists() || is_symlink_path(&direct) {
        return Some((name.to_string(), direct));
    }
    None
}

/// Result of rewriting plain relative `Sheetfile` properties in a saved design-block schematic
/// so they resolve from `block_dir` to the exact same files they resolved to from the source sheet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RewrittenSubsheetPlan {
    /// Block schematic text with plain relative `Sheetfile` paths rewritten relative to `block_dir`.
    pub schematic_text: String,
    /// `(sheetfile_written_in_block, expected_resolved_target_path)` for every resolvable direct
    /// `(sheet ...)` in the block, checked right before writing.
    pub expected_targets: Vec<(String, PathBuf)>,
    /// Missing or unreadable sub-sheets (direct or nested) reported via the shared C1e warning.
    pub missing_files: Vec<String>,
    /// Display names of referenced direct child sheets whose resolved file lies outside `block_dir`.
    pub external_children: Vec<String>,
    /// Number of direct `(sheet ...)` items in the block.
    pub direct_sheet_count: usize,
}

fn is_var_or_abs_sheetfile(raw: &str) -> bool {
    if raw.contains("${") {
        return true;
    }
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return true;
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return true;
    }
    Path::new(raw).is_absolute()
}

fn path_is_inside(child: &Path, dir: &Path) -> bool {
    let norm_child = super::design_block_sheet::lexical_normalize(child);
    let norm_dir = super::design_block_sheet::lexical_normalize(dir);
    let canon_child = fs::canonicalize(&norm_child).unwrap_or(norm_child);
    let canon_dir = fs::canonicalize(&norm_dir).unwrap_or(norm_dir);
    canon_child.starts_with(&canon_dir)
}

fn windows_drive_prefix(p: &Path) -> Option<u8> {
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        Some(b[0].to_ascii_uppercase())
    } else {
        None
    }
}

/// Compute a portable forward-slash relative path from `from_dir` to `to_file`.
/// If the paths live on different Windows drives / prefixes (cannot be made relative), returns
/// the normalized absolute path of `to_file` with forward slashes.
pub fn relative_path_between(from_dir: &Path, to_file: &Path) -> String {
    use std::path::Component;
    if let (Some(da), Some(db)) = (windows_drive_prefix(from_dir), windows_drive_prefix(to_file))
        && da != db
    {
        return to_file.to_string_lossy().replace('\\', "/");
    }
    let from = super::design_block_sheet::lexical_normalize(from_dir);
    let to = super::design_block_sheet::lexical_normalize(to_file);
    let from_comps: Vec<Component<'_>> = from.components().collect();
    let to_comps: Vec<Component<'_>> = to.components().collect();

    // Check root/prefix compatibility (handles Windows drive letters and UNC prefixes).
    let prefix_matches = match (from_comps.first(), to_comps.first()) {
        (Some(Component::Prefix(a)), Some(Component::Prefix(b))) => {
            a.as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
        }
        (Some(Component::RootDir), Some(Component::RootDir)) => true,
        (Some(Component::Prefix(_)), _) | (_, Some(Component::Prefix(_))) => false,
        (Some(Component::RootDir), _) | (_, Some(Component::RootDir)) => false,
        _ => true,
    };
    if !prefix_matches {
        return to.to_string_lossy().replace('\\', "/");
    }

    let mut common = 0usize;
    while common < from_comps.len() && common < to_comps.len() {
        let same = match (from_comps[common], to_comps[common]) {
            (Component::Normal(a), Component::Normal(b)) => a == b,
            (Component::RootDir, Component::RootDir) => true,
            (Component::Prefix(a), Component::Prefix(b)) => a
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy()),
            _ => from_comps[common] == to_comps[common],
        };
        if !same {
            break;
        }
        common += 1;
    }

    let mut parts: Vec<String> = Vec::new();
    for c in &from_comps[common..] {
        if matches!(c, Component::Normal(_)) {
            parts.push("..".into());
        }
    }
    for c in &to_comps[common..] {
        if let Component::Normal(seg) = c {
            parts.push(seg.to_string_lossy().into_owned());
        }
    }
    if parts.is_empty() {
        to.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| to.to_string_lossy().replace('\\', "/"))
    } else {
        parts.join("/")
    }
}

fn same_resolved_file(a: &Path, b: &Path) -> bool {
    let na = super::design_block_sheet::lexical_normalize(a);
    let nb = super::design_block_sheet::lexical_normalize(b);
    if super::design_block_sheet::same_path(&na, &nb) {
        return true;
    }
    match (fs::canonicalize(&na), fs::canonicalize(&nb)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

/// Prepare a selection schematic that may contain `(sheet ...)` items for saving into `block_dir`
/// (C1d):
/// 1. Plain relative `Sheetfile` values are resolved against `source_sheet_path` and rewritten
///    relative to `block_dir` (or absolute if on another Windows drive).
/// 2. Variable (`${...}`) and absolute `Sheetfile` values are kept unchanged, letter by letter.
/// 3. Missing/unreadable children (direct or nested) are reported in `missing_files` via the
///    shared `find_missing_subsheets` check; their `Sheetfile` stays unchanged when saved partial.
/// 4. Child files are never copied, written, or moved.
pub fn rewrite_block_subsheet_paths(
    schematic_text: &str,
    source_sheet_path: &Path,
    ancestor_files: &[PathBuf],
    open_texts: &std::collections::HashMap<PathBuf, String>,
    block_dir: &Path,
) -> Result<RewrittenSubsheetPlan, String> {
    let mut tree = super::sexpr::parse(schematic_text)
        .map_err(|e| format!("Invalid schematic content: {e}"))?;
    if tree.key() != "kicad_sch" {
        return Err("Active document is not a KiCad schematic.".into());
    }

    let missing_files = super::design_block_sheet::find_missing_subsheets(
        source_sheet_path,
        ancestor_files,
        open_texts,
        Some(&tree),
    );
    let paths = super::schematic_hierarchy::SheetPaths::for_ancestors(ancestor_files);
    let norm_src = super::design_block_sheet::lexical_normalize(source_sheet_path);
    let src_dir = norm_src.parent().unwrap_or_else(|| Path::new(""));
    let norm_block_dir = super::design_block_sheet::lexical_normalize(block_dir);

    let mut expected_targets: Vec<(String, PathBuf)> = Vec::new();
    let mut external_children: Vec<String> = Vec::new();
    let mut direct_sheet_count = 0usize;
    let mut changed = false;

    for child in tree.items_mut() {
        if child.key() != "sheet" {
            continue;
        }
        direct_sheet_count += 1;
        let Some(raw) = child.sheet_file() else {
            continue;
        };
        if raw.trim().is_empty() {
            continue;
        }

        let expanded = paths.resolve(&raw);
        let resolved = if Path::new(&expanded).is_absolute() {
            super::design_block_sheet::lexical_normalize(Path::new(&expanded))
        } else {
            super::design_block_sheet::lexical_normalize(&src_dir.join(&expanded))
        };
        let is_open = open_texts
            .keys()
            .any(|p| super::design_block_sheet::same_path(p, &resolved));
        // Match `find_missing_subsheets`: require exact OS existence (`resolved.is_file()`), and
        // only normalize casing via `find_existing_sheet_file` when the file actually opens at
        // `resolved` (so on Linux `${BLOCKS}/Sub.kicad_sch` never falsely matches `sub.kicad_sch`).
        let on_disk = if resolved.is_file() {
            super::design_block_sheet::find_existing_sheet_file(&resolved, ancestor_files)
                .or_else(|| Some(resolved.clone()))
        } else {
            None
        };
        let exists = is_open || on_disk.is_some();
        let target = on_disk.unwrap_or(resolved);
        let var_or_abs = is_var_or_abs_sheetfile(&raw);

        let final_sf = if var_or_abs {
            // Rule 2: variable and absolute names stay unchanged letter by letter.
            raw.clone()
        } else {
            // Rule 1 (for both existing and missing plain relative children): rewrite relative to
            // `block_dir` pointing to where the file was expected so partial saves never leave a
            // doubled path or silently hijack a same-named file inside `block_dir`.
            let rewritten = relative_path_between(&norm_block_dir, &target);
            if rewritten != raw {
                // Update the Sheetfile property node in place.
                for item in child.items_mut() {
                    if item.key() == "property"
                        && item.arg(0).eq_ignore_ascii_case("Sheetfile")
                        && item.items().len() >= 3
                    {
                        item.items_mut()[2] = super::sexpr::quote(&rewritten);
                        changed = true;
                        break;
                    }
                }
            }
            rewritten
        };

        // Include every plain relative child (existing or missing) and every existing var/abs child
        // in the Rule 6 read-back check.
        if !var_or_abs || exists {
            expected_targets.push((final_sf.clone(), target.clone()));
        }
        if exists && !path_is_inside(&target, &norm_block_dir) {
            let display = target
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| raw.clone());
            if !external_children.contains(&display) {
                external_children.push(display);
            }
        }
    }

    let out_text = if changed {
        tree.to_file()
    } else {
        schematic_text.to_string()
    };

    Ok(RewrittenSubsheetPlan {
        schematic_text: out_text,
        expected_targets,
        missing_files,
        external_children,
        direct_sheet_count,
    })
}

/// Rule 6: Re-parse `schematic_text` and verify that every expected child sheet resolves from
/// `block_sch_path` (inside the block's folder) to the exact same file it resolved to from the
/// source schematic. Returns `Err` (writing nothing) on any mismatch.
pub fn verify_block_subsheet_targets(
    schematic_text: &str,
    block_sch_path: &Path,
    ancestor_files: &[PathBuf],
    expected_targets: &[(String, PathBuf)],
) -> Result<(), String> {
    let tree = super::sexpr::parse(schematic_text)
        .map_err(|e| format!("Invalid schematic content: {e}"))?;
    if tree.key() != "kicad_sch" {
        return Err("Active document is not a KiCad schematic.".into());
    }
    if expected_targets.is_empty() {
        return Ok(());
    }

    let mut actual_sheetfiles: Vec<String> = Vec::new();
    for sh in tree.all("sheet") {
        if let Some(sf) = sh.sheet_file() {
            actual_sheetfiles.push(sf);
        }
    }

    let paths = super::schematic_hierarchy::SheetPaths::for_ancestors(ancestor_files);
    let norm_block_sch = super::design_block_sheet::lexical_normalize(block_sch_path);
    let block_dir = norm_block_sch.parent().unwrap_or_else(|| Path::new(""));

    for (sf, expected_target) in expected_targets {
        if !actual_sheetfiles.iter().any(|a| a == sf) {
            return Err(format!(
                "Verification failed: expected child sheet '{sf}' is missing from the prepared block; nothing was saved."
            ));
        }
        let expanded = paths.resolve(sf);
        let resolved = if Path::new(&expanded).is_absolute() {
            super::design_block_sheet::lexical_normalize(Path::new(&expanded))
        } else if sf.contains("${") {
            // A text variable expanding to a relative path (e.g. BLOCKS="blocks") is preserved
            // verbatim in the block and resolves against the destination project/sheet folder.
            let var_base = ancestor_files
                .first()
                .and_then(|p| super::design_block_sheet::lexical_normalize(p).parent().map(Path::to_path_buf))
                .unwrap_or_else(|| block_dir.to_path_buf());
            super::design_block_sheet::lexical_normalize(&var_base.join(&expanded))
        } else {
            super::design_block_sheet::lexical_normalize(&block_dir.join(&expanded))
        };
        if !same_resolved_file(&resolved, expected_target) {
            return Err(format!(
                "Verification failed: child sheet '{sf}' would resolve to '{}' from the block folder instead of '{}'; nothing was saved.",
                resolved.display(),
                expected_target.display()
            ));
        }
    }
    Ok(())
}

/// Status-line note appended after saving a block that references sub-sheets (Rule 4).
pub fn subsheet_save_status_note(
    direct_sheet_count: usize,
    external_children: &[String],
) -> Option<String> {
    if direct_sheet_count == 0 {
        return None;
    }
    if external_children.len() == 1 {
        Some(format!(
            "The block uses {}. This file is not copied.",
            external_children[0]
        ))
    } else if external_children.len() > 1 {
        Some(format!(
            "The block uses {}. These files are not copied.",
            external_children.join(", ")
        ))
    } else {
        Some("Referenced child sheets are not copied.".into())
    }
}

/// Validate that `schematic_text` is a KiCad schematic containing NO nested `(sheet ...)` items.
pub fn check_schematic_has_no_nested_sheets(schematic_text: &str) -> Result<(), String> {
    let tree = super::sexpr::parse(schematic_text)
        .map_err(|e| format!("Invalid schematic content: {e}"))?;
    if tree.key() != "kicad_sch" {
        return Err("Active document is not a KiCad schematic.".into());
    }
    if tree.all("sheet").next().is_some() {
        return Err("Design blocks with nested sheets are not supported.".into());
    }
    Ok(())
}

/// Merge non-mandatory user fields from a sheet into an existing block's field list
/// (`sch_design_block_utils.cpp:181-190`): overwrites matching keys while preserving extra fields
/// already on the block.
pub fn merge_sheet_fields_into_block(
    block_fields: &[(String, String)],
    sheet_fields: &[(String, String)],
) -> Vec<(String, String)> {
    let mut out = block_fields.to_vec();
    for (k, v) in sheet_fields {
        let kt = k.trim();
        if kt.is_empty()
            || kt.eq_ignore_ascii_case("Sheetname")
            || kt.eq_ignore_ascii_case("Sheetfile")
        {
            continue;
        }
        if let Some(existing) = out.iter_mut().find(|(ek, _)| ek == k) {
            existing.1 = v.clone();
        } else {
            out.push((k.clone(), v.clone()));
        }
    }
    out
}

/// Save or update a schematic design block on disk (Step 3a/3b):
/// - Validates name, fields, and absence of nested sheets.
/// - Stages and places `<name>.kicad_sch` and `<name>.json` atomically (`engine::write_atomic`).
/// - On failure at the second file (`.json`), restores `<name>.kicad_sch` to its prior bytes
///   (or deletes only the files and folder this run created for a new block), leaving the library
///   byte-identical.
/// - Preserves existing `.kicad_pcb`, unknown JSON keys, and any other files/subfolders in the
///   block directory.
/// - Checks `expected_stamp` right before writing to detect external edits while the dialog was open.
pub fn save_schematic_design_block(
    req: &SaveSchBlockRequest,
) -> Result<SaveSchBlockOutcome, WriteError> {
    save_schematic_design_block_with_fault(req, None)
}

pub(crate) fn save_schematic_design_block_with_fault(
    req: &SaveSchBlockRequest,
    fault: Option<SaveBlockFault>,
) -> Result<SaveSchBlockOutcome, WriteError> {
    let name = req.name.trim();
    validate_block_name(name).map_err(WriteError::InvalidName)?;
    let fields = validate_fields(&req.fields).map_err(WriteError::InvalidFields)?;
    if !req.allow_nested_sheets {
        check_schematic_has_no_nested_sheets(&req.schematic_text).map_err(|message| {
            WriteError::Io {
                message,
                written_files: Vec::new(),
            }
        })?;
    }

    if !req.lib_dir.is_dir() {
        return Err(WriteError::Io {
            message: format!("Library folder '{}' does not exist.", req.lib_dir.display()),
            written_files: Vec::new(),
        });
    }

    let existing = find_existing_block_dir(&req.lib_dir, name);

    if req.allow_nested_sheets {
        let (target_name, target_dir) = match &existing {
            Some((actual_name, dir)) => (actual_name.as_str(), dir.clone()),
            None => (name, req.lib_dir.join(format!("{name}.{BLOCK_EXT}"))),
        };
        let target_sch = target_dir.join(format!("{target_name}.kicad_sch"));
        verify_block_subsheet_targets(
            &req.schematic_text,
            &target_sch,
            &req.ancestor_files,
            &req.expected_subsheet_targets,
        )
        .map_err(|message| WriteError::Io {
            message,
            written_files: Vec::new(),
        })?;
    }

    match existing {
        None => {
            if req.is_update {
                return Err(WriteError::Io {
                    message: format!(
                        "Design block '{}:{}' does not exist in library.",
                        req.lib_name, name
                    ),
                    written_files: Vec::new(),
                });
            }
            let block_dir = req.lib_dir.join(format!("{name}.{BLOCK_EXT}"));
            fs::create_dir(&block_dir).map_err(|e| WriteError::Io {
                message: format!(
                    "Cannot create design block folder '{}': {e}",
                    block_dir.display()
                ),
                written_files: Vec::new(),
            })?;

            let sch_path = block_dir.join(format!("{name}.kicad_sch"));
            let json_path = block_dir.join(format!("{name}.json"));
            let blank_entry = DesignBlockEntry {
                lib_name: req.lib_name.clone(),
                name: name.to_string(),
                dir: block_dir.clone(),
                schematic: None,
                board: None,
                symlinked: false,
                metadata_path: json_path.clone(),
                description: String::new(),
                keywords: String::new(),
                fields: Vec::new(),
                raw_fields: Default::default(),
                raw_description: None,
                raw_keywords: None,
                extra_json: Default::default(),
                metadata_error: None,
            };
            let json_text = match format_design_block_json(
                &blank_entry,
                &req.description,
                &req.keywords,
                &fields,
            ) {
                Ok(t) => t,
                Err(message) => {
                    let _ = fs::remove_dir(&block_dir);
                    return Err(WriteError::Io {
                        message,
                        written_files: Vec::new(),
                    });
                }
            };

            let write_sch = if fault == Some(SaveBlockFault::WriteSch) {
                Err("injected write_sch failure".to_string())
            } else {
                write_file_atomic(&sch_path, req.schematic_text.as_bytes())
            };
            if let Err(e) = write_sch {
                let _ = fs::remove_file(&sch_path);
                let _ = fs::remove_dir(&block_dir);
                return Err(WriteError::Io {
                    message: format!("Failed to write '{}': {e}", sch_path.display()),
                    written_files: Vec::new(),
                });
            }

            let write_json = if fault == Some(SaveBlockFault::WriteJson) {
                Err("injected write_json failure".to_string())
            } else {
                write_file_atomic(&json_path, json_text.as_bytes())
            };
            if let Err(e) = write_json {
                let _ = fs::remove_file(&json_path);
                let _ = fs::remove_file(&sch_path);
                let _ = fs::remove_dir(&block_dir);
                return Err(WriteError::Io {
                    message: format!(
                        "Failed to write '{}': {e}. Nothing was saved.",
                        json_path.display()
                    ),
                    written_files: Vec::new(),
                });
            }

            Ok(SaveSchBlockOutcome {
                final_name: name.to_string(),
                final_dir: block_dir,
                sch_path,
                json_path,
                backup_path: None,
                warnings: Vec::new(),
            })
        }
        Some((actual_name, existing_dir)) => {
            if is_symlink_path(&existing_dir) {
                return Err(WriteError::SymlinkRefused(format!(
                    "Refusing to modify symlinked design block '{}'.",
                    existing_dir.display()
                )));
            }
            let current_entry =
                load_block_entry(&req.lib_name, &actual_name, existing_dir.clone(), false);
            let _canon_lib = verify_contained_real_block(&req.lib_dir, &current_entry)?;

            if !req.allow_overwrite || req.expected_stamp.is_none() {
                return Err(WriteError::TargetExists(format!(
                    "Design block '{}:{}' already exists. Confirm overwrite to replace its schematic.",
                    req.lib_name, actual_name
                )));
            }

            let (fresh, cur_stamp) =
                load_fresh_with_stamp(&current_entry).map_err(|message| WriteError::Io {
                    message,
                    written_files: Vec::new(),
                })?;
            if let Some(ref exp) = req.expected_stamp
                && cur_stamp != *exp
            {
                return Err(WriteError::ExternalConflict(
                    "This design block was changed on disk while the dialog was open. Reload to avoid overwriting external changes."
                        .into(),
                ));
            }

            if fresh.metadata_error.is_some() && !req.replace_damaged {
                return Err(WriteError::NeedsDamagedConfirm(
                    "This design block's metadata file is unreadable. Confirm backup to .json.bak before replacing it."
                        .into(),
                ));
            }

            let sch_path = existing_dir.join(format!("{actual_name}.kicad_sch"));
            let json_path = existing_dir.join(format!("{actual_name}.json"));
            let prior_sch: Option<Vec<u8>> = if sch_path.is_file() {
                Some(fs::read(&sch_path).map_err(|e| WriteError::Io {
                    message: format!("Cannot read existing '{}': {e}", sch_path.display()),
                    written_files: Vec::new(),
                })?)
            } else {
                None
            };
            let prior_json: Option<Vec<u8>> = if json_path.is_file() {
                Some(fs::read(&json_path).map_err(|e| WriteError::Io {
                    message: format!("Cannot read existing '{}': {e}", json_path.display()),
                    written_files: Vec::new(),
                })?)
            } else {
                None
            };

            let json_text = format_design_block_json(
                &fresh,
                &req.description,
                &req.keywords,
                &fields,
            )
            .map_err(|message| WriteError::Io {
                message,
                written_files: Vec::new(),
            })?;

            // Optional backup of unreadable metadata before writing.
            let mut backup_path: Option<PathBuf> = None;
            if fresh.metadata_error.is_some() && req.replace_damaged && json_path.is_file() {
                let bak = next_backup_path(&json_path);
                fs::copy(&json_path, &bak).map_err(|e| WriteError::Io {
                    message: format!("Failed to back up unreadable metadata to '{}': {e}", bak.display()),
                    written_files: Vec::new(),
                })?;
                backup_path = Some(bak);
            }

            let write_sch = if fault == Some(SaveBlockFault::WriteSch) {
                Err("injected write_sch failure".to_string())
            } else {
                write_file_atomic(&sch_path, req.schematic_text.as_bytes())
            };
            if let Err(e) = write_sch {
                if let Some(ref bak) = backup_path {
                    let _ = fs::remove_file(bak);
                }
                return Err(WriteError::Io {
                    message: format!(
                        "Failed to write '{}': {e}. Nothing was changed.",
                        sch_path.display()
                    ),
                    written_files: Vec::new(),
                });
            }

            let write_json = if fault == Some(SaveBlockFault::WriteJson) {
                Err("injected write_json failure".to_string())
            } else {
                write_file_atomic(&json_path, json_text.as_bytes())
            };
            if let Err(e) = write_json {
                // Roll back .kicad_sch (and any .json.bak) so the library stays byte-identical.
                let mut msg = format!(
                    "Failed to write '{}': {e}. Previous schematic restored.",
                    json_path.display()
                );
                let restore_res = match &prior_sch {
                    Some(old) => write_file_atomic(&sch_path, old),
                    None => fs::remove_file(&sch_path).map_err(|err| err.to_string()),
                };
                let mut stuck_files = Vec::new();
                if let Err(re) = restore_res {
                    msg = format!(
                        "Failed to write '{}': {e}, and '{}' could not be put back: {re}",
                        json_path.display(),
                        sch_path.display()
                    );
                    stuck_files.push(sch_path.clone());
                }
                if let Some(ref old_j) = prior_json {
                    let _ = write_file_atomic(&json_path, old_j);
                }
                if let Some(ref bak) = backup_path {
                    let _ = fs::remove_file(bak);
                }
                return Err(WriteError::Io {
                    message: msg,
                    written_files: stuck_files,
                });
            }

            Ok(SaveSchBlockOutcome {
                final_name: actual_name,
                final_dir: existing_dir,
                sch_path,
                json_path,
                backup_path,
                warnings: Vec::new(),
            })
        }
    }
}

/// Result of analyzing a schematic selection for Step 3b (Save Selection / Update from Selection).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreparedSelection {
    /// Sole selected item is a `(sheet ...)` symbol -> delegates to Step 3a on that child sheet
    /// (`sch_design_block_utils.cpp:253`, `:466`).
    SingleSheet {
        sheet_uuid: String,
        sheet_name: String,
        sheet_file: String,
        fields: Vec<(String, String)>,
    },
    /// Standalone schematic built from the selected items, plus the post-write group update plan.
    Items {
        schematic_text: String,
        /// Non-empty name of the stripped single outer group (for Save Selection default name).
        default_name: Option<String>,
        /// UUID of the stripped outer group, if any.
        outer_group_uuid: Option<String>,
        /// Whether `outer_group_uuid` already had a non-empty `(lib_id ...)`.
        outer_group_has_link: bool,
        /// For `outer_group_uuid == None`: groupable member UUIDs for `DesignBlockCreate`.
        /// For `outer_group_uuid == Some(_)`: extra groupable UUIDs to add via `DesignBlockExtend`.
        member_uuids: Vec<String>,
    },
}

fn sexpr_item_uuid(node: &super::sexpr::Sexpr) -> Option<String> {
    let u = if node.key() == "rule_area" {
        node.at(&["polyline", "uuid"])
    } else {
        node.get("uuid")
            .or_else(|| node.get("tstamp"))
            .or_else(|| {
                node.get("id")
                    .filter(|_| matches!(node.key(), "group" | "generated"))
            })
    };
    u.map(|n| n.arg(0)).filter(|s| !s.is_empty())
}

fn sexpr_group_members(group: &super::sexpr::Sexpr) -> Vec<String> {
    let Some(m) = group.get("members") else {
        return Vec::new();
    };
    (1..m.items().len()).map(|j| m.arg(j - 1)).collect()
}

/// Recursively collect every `(uuid "...")` / `(tstamp "...")` string appearing anywhere inside
/// `node` (used to distinguish a truly deleted/dead group member from an item that IS present in
/// the sheet text but failed to index).
fn collect_all_uuids_in_node(
    node: &super::sexpr::Sexpr,
    out: &mut std::collections::HashSet<String>,
) {
    if matches!(node.key(), "uuid" | "tstamp") {
        let u = node.arg(0);
        if !u.is_empty() {
            out.insert(u);
        }
        return;
    }
    for child in node.items().iter().skip(1) {
        collect_all_uuids_in_node(child, out);
    }
}

fn is_schematic_selection_item(key: &str) -> bool {
    !matches!(
        key,
        "" | "version"
            | "generator"
            | "generator_version"
            | "uuid"
            | "paper"
            | "title_block"
            | "lib_symbols"
            | "sheet_instances"
            | "symbol_instances"
            | "embedded_fonts"
            | "embedded_files"
            | "bus_alias"
    )
}

/// Extract a standalone `(kicad_sch ...)` from the selected top-level UUIDs on `full_sch_text`
/// (Step 3b: Save Selection as Design Block / Update Design Block from Selection).
///
/// - When `selected_uuids` has a single `(sheet ...)`, returns `PreparedSelection::SingleSheet`
///   to delegate to Step 3a (matching KiCad 17.4).
/// - Refuses any selection containing a `(sheet ...)` at ANY depth, including inside a selected
///   `(group ...)` (deliberate safety difference from 17.4, which only checks top-level items).
/// - Strips a single selected outer group (or, on Update, the sole selected group linked to
///   `target_lib_id`), keeping inner groups and their children recursively.
/// - Includes only the `(lib_symbols ...)` definitions referenced by the selected symbols
///   (plus any transitive `(extends ...)` parent symbols).
pub fn prepare_selection_schematic(
    full_sch_text: &str,
    selected_uuids: &[String],
    target_lib_id: Option<&str>,
) -> Result<PreparedSelection, String> {
    use super::sexpr::{Sexpr, atom, list, quote};
    use std::collections::{HashMap, HashSet};

    let tree = super::sexpr::parse(full_sch_text)
        .map_err(|e| format!("Invalid schematic content: {e}"))?;
    if tree.key() != "kicad_sch" {
        return Err("Active document is not a KiCad schematic.".into());
    }

    // Index all top-level schematic items by UUID, and also collect every UUID occurring inside any
    // non-group top-level node so we can distinguish truly dead/deleted group members from items
    // that exist in the sheet text but failed to index.
    let mut by_uuid: HashMap<String, &Sexpr> = HashMap::new();
    let mut groups: HashMap<String, &Sexpr> = HashMap::new();
    let mut ordered_items: Vec<(String, &Sexpr)> = Vec::new();
    let mut all_non_group_uuids: HashSet<String> = HashSet::new();
    for item in tree.items().iter().skip(1) {
        if item.key() != "group" {
            collect_all_uuids_in_node(item, &mut all_non_group_uuids);
        }
        if !is_schematic_selection_item(item.key()) {
            continue;
        }
        if let Some(u) = sexpr_item_uuid(item) {
            if item.key() == "group" {
                groups.insert(u.clone(), item);
            }
            by_uuid.insert(u.clone(), item);
            ordered_items.push((u, item));
        }
    }

    // Deduplicate selected UUIDs; refuse if any selected UUID is missing from the schematic
    // (never silently drop items).
    let mut sel: Vec<String> = Vec::new();
    let mut sel_seen: HashSet<String> = HashSet::new();
    for u in selected_uuids {
        if !by_uuid.contains_key(u) {
            return Err(format!(
                "Selected item '{u}' could not be found in the schematic; nothing was saved."
            ));
        }
        if sel_seen.insert(u.clone()) {
            sel.push(u.clone());
        }
    }
    if sel.is_empty() {
        return Err("Please select some items to save as a design block.".into());
    }

    // Single selected (sheet ...) -> delegate to Step 3a on that child sheet.
    if sel.len() == 1
        && let Some(node) = by_uuid.get(&sel[0])
        && node.key() == "sheet"
    {
        let mut sheet_name = String::new();
        let mut sheet_file = String::new();
        let mut fields = Vec::new();
        for prop in node.all("property") {
            let k = prop.arg(0);
            let v = prop.arg(1);
            if k.eq_ignore_ascii_case("Sheetname") {
                sheet_name = v.trim().to_string();
            } else if k.eq_ignore_ascii_case("Sheetfile") {
                sheet_file = v.trim().to_string();
            } else if !k.trim().is_empty() {
                fields.push((k, v));
            }
        }
        return Ok(PreparedSelection::SingleSheet {
            sheet_uuid: sel[0].clone(),
            sheet_name,
            sheet_file,
            fields,
        });
    }

    // Rule 5 (matches KiCad 17.4): refuse a `(sheet ...)` selected directly alongside other items;
    // a `(sheet ...)` inside a selected group (linked or unlinked) is allowed.
    for u in &sel {
        if let Some(node) = by_uuid.get(u)
            && node.key() == "sheet"
        {
            return Err("Design blocks with nested sheets are not supported.".into());
        }
    }

    // Identify outer group to strip (and any extra items for Update from Selection).
    let mut outer_group_uuid: Option<String> = None;
    let mut outer_group_has_link = false;
    let mut default_name: Option<String> = None;
    let mut extra_uuids: Vec<String> = Vec::new();

    if sel.len() == 1 && groups.contains_key(&sel[0]) {
        outer_group_uuid = Some(sel[0].clone());
    } else if let Some(want_lib_id) = target_lib_id {
        for u in &sel {
            if let Some(g) = groups.get(u) {
                let g_lib = g.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
                if g_lib == want_lib_id {
                    if outer_group_uuid.is_some() {
                        return Err(
                            "The selection contains more than one group linked to this design block."
                                .into(),
                        );
                    }
                    outer_group_uuid = Some(u.clone());
                }
            }
        }
    }

    let mut direct_roots: Vec<String> = Vec::new();
    if let Some(ref og_uuid) = outer_group_uuid {
        let og = groups[og_uuid];
        let gname = og.arg(0);
        if !gname.trim().is_empty() {
            default_name = Some(gname.trim().to_string());
        }
        outer_group_has_link = og
            .get("lib_id")
            .map(|n| !n.arg(0).trim().is_empty())
            .unwrap_or(false);
        for m in sexpr_group_members(og) {
            if !by_uuid.contains_key(&m) {
                if all_non_group_uuids.contains(&m) {
                    return Err(format!(
                        "Group member '{m}' is present in the schematic but could not be indexed; nothing was saved."
                    ));
                }
                // Dead member (deleted item left behind in an older file): ignore it.
                continue;
            }
            if !direct_roots.contains(&m) {
                direct_roots.push(m);
            }
        }
        for u in &sel {
            if u != og_uuid {
                extra_uuids.push(u.clone());
                if !direct_roots.contains(u) {
                    direct_roots.push(u.clone());
                }
            }
        }
    } else {
        direct_roots = sel.clone();
    }

    // Expand all inner groups recursively so every inner group AND all of its live members are emitted.
    let mut emit_set: HashSet<String> = HashSet::new();
    let mut queue: Vec<String> = direct_roots.clone();
    while let Some(u) = queue.pop() {
        if !emit_set.insert(u.clone()) {
            continue;
        }
        if let Some(g) = groups.get(&u) {
            for m in sexpr_group_members(g) {
                if !by_uuid.contains_key(&m) {
                    if all_non_group_uuids.contains(&m) {
                        return Err(format!(
                            "Group member '{m}' is present in the schematic but could not be indexed; nothing was saved."
                        ));
                    }
                    continue;
                }
                queue.push(m);
            }
        }
    }
    if emit_set.is_empty() {
        return Err("Please select some items to save as a design block.".into());
    }

    // Collect needed lib_symbols: prefer `lib_name` (sheet-local copy) over `lib_id`, then
    // follow transitive `(extends "...")` parents; refuse if any needed definition is missing.
    let mut needed_libs: Vec<String> = Vec::new();
    let mut needed_set: HashSet<String> = HashSet::new();
    for (u, node) in &ordered_items {
        if emit_set.contains(u) && node.key() == "symbol" {
            let def_key = node
                .get("lib_name")
                .map(|n| n.arg(0))
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    node.get("lib_id")
                        .map(|n| n.arg(0))
                        .filter(|s| !s.is_empty())
                })
                .ok_or_else(|| {
                    format!("Selected symbol '{u}' has neither lib_name nor lib_id; nothing was saved.")
                })?;
            if needed_set.insert(def_key.clone()) {
                needed_libs.push(def_key);
            }
        }
    }
    let mut lib_sym_nodes: Vec<Sexpr> = Vec::new();
    let mut found_defs: HashSet<String> = HashSet::new();
    if let Some(lib_syms) = tree.get("lib_symbols") {
        let all_defs: Vec<&Sexpr> = lib_syms.all("symbol").collect();
        // Transitive closure over (extends "ParentName") within the same library prefix.
        loop {
            let mut added = false;
            for def in &all_defs {
                let id = def.arg(0);
                if !needed_set.contains(&id) {
                    continue;
                }
                if let Some(ext) = def.get("extends").map(|n| n.arg(0))
                    && !ext.is_empty()
                {
                    let parent_id = if ext.contains(':') {
                        ext
                    } else if let Some((ns, _)) = id.split_once(':') {
                        format!("{ns}:{ext}")
                    } else {
                        ext
                    };
                    if needed_set.insert(parent_id.clone()) {
                        needed_libs.push(parent_id);
                        added = true;
                    }
                }
            }
            if !added {
                break;
            }
        }
        for def in all_defs {
            let id = def.arg(0);
            if needed_set.contains(&id) {
                found_defs.insert(id);
                lib_sym_nodes.push(def.clone());
            }
        }
    }
    for req in &needed_libs {
        if !found_defs.contains(req) {
            return Err(format!(
                "Missing symbol definition '{req}' in schematic lib_symbols; nothing was saved."
            ));
        }
    }

    // Assemble standalone (kicad_sch ...), matching KiCad 17.4's fresh `new SCH_SCREEN`:
    // always `(paper "A4")` with no title block.
    let mut root_children: Vec<Sexpr> = Vec::new();
    if let Some(v) = tree.get("version") {
        root_children.push(v.clone());
    } else {
        root_children.push(list("version", [atom("20261130")]));
    }
    if let Some(g) = tree.get("generator") {
        root_children.push(g.clone());
    } else {
        root_children.push(list("generator", [quote("eeschema")]));
    }
    if let Some(gv) = tree.get("generator_version") {
        root_children.push(gv.clone());
    }
    root_children.push(list("uuid", [super::library::uuid()]));
    root_children.push(list("paper", [quote("A4")]));
    root_children.push(list("lib_symbols", lib_sym_nodes));

    // KiCad writes neither pages nor fonts here: only a sheet at the top has those.
    for (u, node) in &ordered_items {
        if emit_set.contains(u) {
            let mut node = (*node).clone();
            as_first_placed(&mut node);
            root_children.push(node);
        }
    }

    let out_tree = list("kicad_sch", root_children);
    let schematic_text = out_tree.to_file();

    let member_uuids = if outer_group_uuid.is_some() {
        extra_uuids
    } else {
        sel
    };

    Ok(PreparedSelection::Items {
        schematic_text,
        default_name,
        outer_group_uuid,
        outer_group_has_link,
        member_uuids,
    })
}

/// Gives a part the reference and unit of the first place in its list, as `SCH_IO_KICAD_SEXPR::saveSymbol` does
/// for a sheet that is in no hierarchy.
fn as_first_placed(node: &mut super::sexpr::Sexpr) {
    if node.key() != "symbol" {
        return;
    }
    let first = node.get("instances").and_then(|i| i.all("project").find_map(|p| p.get("path").cloned()));
    let Some(first) = first else { return };
    if let Some(reference) = first.get("reference").map(|r| r.arg(0)) {
        let field = node.items_mut().iter_mut().find(|p| p.key() == "property" && p.arg(0) == "Reference");
        if let Some(word) = field.and_then(|p| p.items_mut().get_mut(2)) {
            *word = super::sexpr::quote(&reference);
        }
    }
    if let (Some(unit), Some(own)) = (first.get("unit"), node.get_mut("unit")) {
        *own = unit.clone();
    }
}

/// Request for saving or updating a board design block on disk (Step 4b:
/// `saveBoardAsDesignBlock`, `updateDesignBlockFromBoard`, `saveSelectionAsDesignBlock`,
/// `updateDesignBlockFromSelection`).
#[derive(Clone, Debug)]
pub struct SaveBoardBlockRequest {
    pub lib_name: String,
    pub lib_dir: PathBuf,
    pub name: String,
    pub board_text: String,
    /// Metadata written on Save (`is_update == false`). Ignored on Update (`is_update == true`),
    /// where `<name>.json` is left untouched (deliberate improvement over KiCad 17.4).
    pub description: String,
    pub keywords: String,
    pub fields: Vec<(String, String)>,
    /// True for Update from Board / Update from Selection (writes `.kicad_pcb` only; refuses if
    /// the block does not exist or was deleted meanwhile).
    pub is_update: bool,
    /// Must be true to overwrite an existing block (Save) or existing `.kicad_pcb` (Update).
    /// Non-interactive / API calls without explicit overwrite pass `false` -> `WriteError::TargetExists`.
    pub allow_overwrite: bool,
    /// Snapshot of ALL files in the existing block captured BEFORE the confirmation/properties dialog.
    pub expected_stamp: Option<BlockStamp>,
    /// True only after user confirmed backing up unreadable `.json` to `.json.bak` (Save only).
    pub replace_damaged: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveBoardBlockOutcome {
    pub final_name: String,
    pub final_dir: PathBuf,
    pub pcb_path: PathBuf,
    pub json_path: PathBuf,
    pub backup_path: Option<PathBuf>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SaveBoardFault {
    WritePcbTemp,
    WriteJsonTemp,
    RenamePcb,
    RenameJson,
    RestorePcbAfterJsonFail,
    RenameNewDir,
}

/// Write `bytes` to a sibling temp file next to `target`, flush & `sync_all`, copy existing
/// `target` permissions if present (or leave to umask), and return the temp file path WITHOUT
/// renaming yet — so two-file saves can sync both temp files before touching any real file.
fn write_temp_file_synced(target: &Path, bytes: &[u8]) -> Result<PathBuf, String> {
    let parent = target
        .parent()
        .ok_or_else(|| format!("Target '{}' has no parent folder.", target.display()))?;
    let fname = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("block");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{fname}.tmp.{}.{seq}", std::process::id()));
    let existing_perms = fs::metadata(target).ok().map(|m| m.permissions());

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("Cannot write '{}': {e}", target.display()))?;
    if let Err(e) = file.write_all(bytes).and_then(|_| file.sync_all()) {
        let _ = fs::remove_file(&tmp);
        return Err(format!("Cannot flush '{}': {e}", target.display()));
    }
    drop(file);
    if let Some(perms) = existing_perms {
        let _ = fs::set_permissions(&tmp, perms);
    }
    Ok(tmp)
}

/// Resolve an existing file inside `block_dir` matching `want_name` case-insensitively,
/// returning its actual on-disk path (or `block_dir.join(want_name)` if absent).
fn resolve_block_file_ci(block_dir: &Path, want_name: &str) -> PathBuf {
    let exact = block_dir.join(want_name);
    if exact.exists() || is_symlink_path(&exact) {
        return exact;
    }
    let want_lower = want_name.to_lowercase();
    if let Ok(rd) = fs::read_dir(block_dir) {
        for entry in rd.flatten() {
            if let Some(s) = entry.file_name().to_str()
                && s.to_lowercase() == want_lower
            {
                return entry.path();
            }
        }
    }
    exact
}

/// Save or update a board design block on disk (Step 4b):
/// - New block: builds the entire folder under a temporary `.bp-tmp-...staging` name in `lib_dir`,
///   writes and `sync_all`s both `.kicad_pcb` and `.json`, then renames the folder at the end
///   (crash leftovers do not end in `.kicad_block` and are never listed as blocks).
/// - Existing block (Save): checks `verify_contained_real_block`, symlink refusal, `allow_overwrite`,
///   and full-directory `expected_stamp`; writes & `sync_all`s BOTH temp files BEFORE the first
///   rename; keeps the old `.kicad_pcb` as a sibling file until `.json` is renamed into place;
///   restores it on failure (naming the backup file path if restore itself fails).
/// - Existing block (Update): checks `verify_contained_real_block`, symlink refusal, `allow_overwrite`
///   (when `.kicad_pcb` already exists), and full-directory `expected_stamp` (refusing if deleted
///   meanwhile); writes `.kicad_pcb` only, leaving `.json`, `.kicad_sch`, and extra files untouched.
pub fn save_board_design_block(
    req: &SaveBoardBlockRequest,
) -> Result<SaveBoardBlockOutcome, WriteError> {
    save_board_design_block_with_fault(req, None)
}

pub(crate) fn save_board_design_block_with_fault(
    req: &SaveBoardBlockRequest,
    fault: Option<SaveBoardFault>,
) -> Result<SaveBoardBlockOutcome, WriteError> {
    let name = req.name.trim();
    validate_block_name(name).map_err(WriteError::InvalidName)?;
    let fields = if req.is_update {
        Vec::new()
    } else {
        validate_fields(&req.fields).map_err(WriteError::InvalidFields)?
    };
    let parsed = super::sexpr::parse(&req.board_text).map_err(|e| WriteError::Io {
        message: format!("Invalid board content: {e}"),
        written_files: Vec::new(),
    })?;
    if parsed.key() != "kicad_pcb" {
        return Err(WriteError::Io {
            message: "Active document is not a KiCad board.".into(),
            written_files: Vec::new(),
        });
    }
    if !req.lib_dir.is_dir() {
        return Err(WriteError::Io {
            message: format!("Library folder '{}' does not exist.", req.lib_dir.display()),
            written_files: Vec::new(),
        });
    }

    let existing = find_existing_block_dir(&req.lib_dir, name);

    match existing {
        None => {
            if req.is_update || req.expected_stamp.is_some() {
                return Err(WriteError::ExternalConflict(format!(
                    "Design block '{}:{}' no longer exists on disk. Nothing was created.",
                    req.lib_name, name
                )));
            }
            let final_dir = req.lib_dir.join(format!("{name}.{BLOCK_EXT}"));
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let staging_dir = req
                .lib_dir
                .join(format!(".bp-tmp-{name}-{}-{seq}.staging", std::process::id()));
            fs::create_dir(&staging_dir).map_err(|e| WriteError::Io {
                message: format!(
                    "Cannot create temporary design block folder in '{}': {e}",
                    req.lib_dir.display()
                ),
                written_files: Vec::new(),
            })?;

            let staged_pcb = staging_dir.join(format!("{name}.kicad_pcb"));
            let staged_json = staging_dir.join(format!("{name}.json"));
            let blank_entry = DesignBlockEntry {
                lib_name: req.lib_name.clone(),
                name: name.to_string(),
                dir: final_dir.clone(),
                schematic: None,
                board: None,
                symlinked: false,
                metadata_path: final_dir.join(format!("{name}.json")),
                description: String::new(),
                keywords: String::new(),
                fields: Vec::new(),
                raw_fields: Default::default(),
                raw_description: None,
                raw_keywords: None,
                extra_json: Default::default(),
                metadata_error: None,
            };
            let json_text = match format_design_block_json(
                &blank_entry,
                &req.description,
                &req.keywords,
                &fields,
            ) {
                Ok(t) => t,
                Err(message) => {
                    let _ = fs::remove_dir_all(&staging_dir);
                    return Err(WriteError::Io {
                        message,
                        written_files: Vec::new(),
                    });
                }
            };

            let write_pcb = if fault == Some(SaveBoardFault::WritePcbTemp) {
                Err("injected write_pcb_temp failure".to_string())
            } else {
                write_temp_file_synced(&staged_pcb, req.board_text.as_bytes()).and_then(|tmp| {
                    fs::rename(&tmp, &staged_pcb).map_err(|e| {
                        let _ = fs::remove_file(&tmp);
                        e.to_string()
                    })
                })
            };
            if let Err(e) = write_pcb {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(WriteError::Io {
                    message: format!("Failed to write '{}': {e}", staged_pcb.display()),
                    written_files: Vec::new(),
                });
            }

            let write_json = if fault == Some(SaveBoardFault::WriteJsonTemp) {
                Err("injected write_json_temp failure".to_string())
            } else {
                write_temp_file_synced(&staged_json, json_text.as_bytes()).and_then(|tmp| {
                    fs::rename(&tmp, &staged_json).map_err(|e| {
                        let _ = fs::remove_file(&tmp);
                        e.to_string()
                    })
                })
            };
            if let Err(e) = write_json {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(WriteError::Io {
                    message: format!(
                        "Failed to write '{}': {e}. Nothing was saved.",
                        staged_json.display()
                    ),
                    written_files: Vec::new(),
                });
            }

            let rename_dir = if fault == Some(SaveBoardFault::RenameNewDir) {
                Err("injected rename_new_dir failure".to_string())
            } else {
                fs::rename(&staging_dir, &final_dir).map_err(|e| e.to_string())
            };
            if let Err(e) = rename_dir {
                let _ = fs::remove_dir_all(&staging_dir);
                return Err(WriteError::Io {
                    message: format!(
                        "Failed to place new design block folder '{}': {e}. Nothing was saved.",
                        final_dir.display()
                    ),
                    written_files: Vec::new(),
                });
            }

            Ok(SaveBoardBlockOutcome {
                final_name: name.to_string(),
                pcb_path: final_dir.join(format!("{name}.kicad_pcb")),
                json_path: final_dir.join(format!("{name}.json")),
                final_dir,
                backup_path: None,
                warnings: Vec::new(),
            })
        }
        Some((actual_name, existing_dir)) => {
            if is_symlink_path(&existing_dir) {
                return Err(WriteError::SymlinkRefused(format!(
                    "Refusing to modify symlinked design block '{}'.",
                    existing_dir.display()
                )));
            }
            let current_entry =
                load_block_entry(&req.lib_name, &actual_name, existing_dir.clone(), false);
            let _canon_lib = verify_contained_real_block(&req.lib_dir, &current_entry)?;

            let pcb_path = resolve_block_file_ci(&existing_dir, &format!("{actual_name}.kicad_pcb"));
            let json_path = resolve_block_file_ci(&existing_dir, &format!("{actual_name}.json"));
            if is_symlink_path(&pcb_path) {
                return Err(WriteError::SymlinkRefused(format!(
                    "Refusing to modify symlinked board file '{}'.",
                    pcb_path.display()
                )));
            }
            if !req.is_update && is_symlink_path(&json_path) {
                return Err(WriteError::SymlinkRefused(format!(
                    "Refusing to modify symlinked metadata file '{}'.",
                    json_path.display()
                )));
            }

            let pcb_exists = pcb_path.is_file();
            let needs_overwrite_confirm = if req.is_update { pcb_exists } else { true };
            if needs_overwrite_confirm && !req.allow_overwrite {
                return Err(WriteError::TargetExists(format!(
                    "Design block '{}:{}' already exists. Confirm overwrite to replace its layout.",
                    req.lib_name, actual_name
                )));
            }

            let (fresh, cur_stamp) =
                load_fresh_with_stamp(&current_entry).map_err(|message| WriteError::Io {
                    message,
                    written_files: Vec::new(),
                })?;
            match &req.expected_stamp {
                Some(exp) if cur_stamp != *exp => {
                    return Err(WriteError::ExternalConflict(
                        "This design block was changed on disk while the dialog was open. Reload to avoid overwriting external changes."
                            .into(),
                    ));
                }
                None => {
                    return Err(WriteError::TargetExists(format!(
                        "Design block '{}:{}' already exists on disk. Reload and confirm overwrite.",
                        req.lib_name, actual_name
                    )));
                }
                Some(_) => {}
            }

            if req.is_update {
                // Update writes `.kicad_pcb` only; `.json`, `.kicad_sch`, and extras stay untouched.
                let tmp_pcb = if fault == Some(SaveBoardFault::WritePcbTemp) {
                    Err("injected write_pcb_temp failure".to_string())
                } else {
                    write_temp_file_synced(&pcb_path, req.board_text.as_bytes())
                }
                .map_err(|e| WriteError::Io {
                    message: format!("Failed to write '{}': {e}. Nothing was changed.", pcb_path.display()),
                    written_files: Vec::new(),
                })?;

                let rename_res = if fault == Some(SaveBoardFault::RenamePcb) {
                    Err("injected rename_pcb failure".to_string())
                } else {
                    fs::rename(&tmp_pcb, &pcb_path).map_err(|e| e.to_string())
                };
                if let Err(e) = rename_res {
                    let _ = fs::remove_file(&tmp_pcb);
                    return Err(WriteError::Io {
                        message: format!("Failed to replace '{}': {e}. Nothing was changed.", pcb_path.display()),
                        written_files: Vec::new(),
                    });
                }

                return Ok(SaveBoardBlockOutcome {
                    final_name: actual_name,
                    final_dir: existing_dir,
                    pcb_path,
                    json_path,
                    backup_path: None,
                    warnings: Vec::new(),
                });
            }

            // Save overwriting an existing block: writes BOTH `.kicad_pcb` and `.json`.
            if fresh.metadata_error.is_some() && !req.replace_damaged {
                return Err(WriteError::NeedsDamagedConfirm(
                    "This design block's metadata file is unreadable. Confirm backup to .json.bak before replacing it."
                        .into(),
                ));
            }
            let json_text = format_design_block_json(
                &fresh,
                &req.description,
                &req.keywords,
                &fields,
            )
            .map_err(|message| WriteError::Io {
                message,
                written_files: Vec::new(),
            })?;

            // Optional backup of unreadable metadata before staging.
            let mut backup_path: Option<PathBuf> = None;
            if fresh.metadata_error.is_some() && req.replace_damaged && json_path.is_file() {
                let bak = next_backup_path(&json_path);
                fs::copy(&json_path, &bak).map_err(|e| WriteError::Io {
                    message: format!("Failed to back up unreadable metadata to '{}': {e}", bak.display()),
                    written_files: Vec::new(),
                })?;
                backup_path = Some(bak);
            }

            // Phase 1: write and sync BOTH temp files completely BEFORE the first rename.
            let tmp_pcb = if fault == Some(SaveBoardFault::WritePcbTemp) {
                Err("injected write_pcb_temp failure".to_string())
            } else {
                write_temp_file_synced(&pcb_path, req.board_text.as_bytes())
            };
            let tmp_pcb = match tmp_pcb {
                Ok(p) => p,
                Err(e) => {
                    if let Some(ref bak) = backup_path {
                        let _ = fs::remove_file(bak);
                    }
                    return Err(WriteError::Io {
                        message: format!("Failed to write '{}': {e}. Nothing was changed.", pcb_path.display()),
                        written_files: Vec::new(),
                    });
                }
            };

            let tmp_json = if fault == Some(SaveBoardFault::WriteJsonTemp) {
                Err("injected write_json_temp failure".to_string())
            } else {
                write_temp_file_synced(&json_path, json_text.as_bytes())
            };
            let tmp_json = match tmp_json {
                Ok(p) => p,
                Err(e) => {
                    let _ = fs::remove_file(&tmp_pcb);
                    if let Some(ref bak) = backup_path {
                        let _ = fs::remove_file(bak);
                    }
                    return Err(WriteError::Io {
                        message: format!("Failed to write '{}': {e}. Nothing was changed.", json_path.display()),
                        written_files: Vec::new(),
                    });
                }
            };

            // Phase 2: keep the old `.kicad_pcb` as a sibling file on disk until `.json` is in place.
            let old_pcb_backup: Option<PathBuf> = if pcb_exists {
                let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
                let bak = existing_dir.join(format!(
                    ".{actual_name}.kicad_pcb.bp-old.{}.{seq}",
                    std::process::id()
                ));
                if let Err(e) = fs::rename(&pcb_path, &bak) {
                    let _ = fs::remove_file(&tmp_pcb);
                    let _ = fs::remove_file(&tmp_json);
                    if let Some(ref jbak) = backup_path {
                        let _ = fs::remove_file(jbak);
                    }
                    return Err(WriteError::Io {
                        message: format!("Failed to preserve existing '{}': {e}. Nothing was changed.", pcb_path.display()),
                        written_files: Vec::new(),
                    });
                }
                Some(bak)
            } else {
                None
            };

            let rename_pcb = if fault == Some(SaveBoardFault::RenamePcb) {
                Err("injected rename_pcb failure".to_string())
            } else {
                fs::rename(&tmp_pcb, &pcb_path).map_err(|e| e.to_string())
            };
            if let Err(e) = rename_pcb {
                let _ = fs::remove_file(&tmp_pcb);
                let _ = fs::remove_file(&tmp_json);
                if let Some(ref jbak) = backup_path {
                    let _ = fs::remove_file(jbak);
                }
                let mut msg = format!("Failed to replace '{}': {e}. Nothing was changed.", pcb_path.display());
                let mut stuck = Vec::new();
                if let Some(ref old_bak) = old_pcb_backup {
                    if let Err(re) = fs::rename(old_bak, &pcb_path) {
                        msg = format!(
                            "Failed to replace '{}': {e}, and restoring the previous board from '{}' failed: {re}",
                            pcb_path.display(),
                            old_bak.display()
                        );
                        stuck.push(old_bak.clone());
                    }
                }
                return Err(WriteError::Io {
                    message: msg,
                    written_files: stuck,
                });
            }

            let rename_json = if matches!(
                fault,
                Some(SaveBoardFault::RenameJson | SaveBoardFault::RestorePcbAfterJsonFail)
            ) {
                Err("injected rename_json failure".to_string())
            } else {
                fs::rename(&tmp_json, &json_path).map_err(|e| e.to_string())
            };
            if let Err(e) = rename_json {
                let _ = fs::remove_file(&tmp_json);
                if let Some(ref jbak) = backup_path {
                    let _ = fs::remove_file(jbak);
                }
                let restore_res: Result<(), String> = if fault == Some(SaveBoardFault::RestorePcbAfterJsonFail) {
                    Err("injected restore_pcb failure".to_string())
                } else {
                    match &old_pcb_backup {
                        Some(old_bak) => fs::rename(old_bak, &pcb_path).map_err(|err| err.to_string()),
                        None => fs::remove_file(&pcb_path).map_err(|err| err.to_string()),
                    }
                };
                match restore_res {
                    Ok(()) => {
                        return Err(WriteError::Io {
                            message: format!(
                                "Failed to replace '{}': {e}. Previous layout restored.",
                                json_path.display()
                            ),
                            written_files: Vec::new(),
                        });
                    }
                    Err(re) => {
                        let kept_note = match &old_pcb_backup {
                            Some(old_bak) => format!(
                                " Previous layout is still kept at '{}'.",
                                old_bak.display()
                            ),
                            None => String::new(),
                        };
                        return Err(WriteError::Io {
                            message: format!(
                                "Failed to replace '{}': {e}, and '{}' could not be restored: {re}.{kept_note}",
                                json_path.display(),
                                pcb_path.display()
                            ),
                            written_files: vec![pcb_path],
                        });
                    }
                }
            }

            // Both files are safely in place; remove the kept old-board sibling backup.
            if let Some(ref old_bak) = old_pcb_backup {
                let _ = fs::remove_file(old_bak);
            }

            Ok(SaveBoardBlockOutcome {
                final_name: actual_name,
                final_dir: existing_dir,
                pcb_path,
                json_path,
                backup_path,
                warnings: Vec::new(),
            })
        }
    }
}

/// Result of analyzing a board selection for Step 4b (Save Selection / Update from Selection).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreparedBoardSelection {
    pub board_text: String,
    /// Non-empty name of the stripped single outer `PCB_GROUP` (for Save Selection default name).
    pub default_name: Option<String>,
    /// UUID of the stripped outer group (or generator on Update), if any.
    pub outer_group_uuid: Option<String>,
    /// True if `outer_group_uuid` is a `(generated ...)` rather than a `(group ...)`.
    pub outer_is_generator: bool,
    /// Whether `outer_group_uuid` already had a non-empty `(lib_id ...)`.
    pub outer_group_has_link: bool,
    /// For `outer_group_uuid == None`: top-level groupable member UUIDs for `DesignBlockCreate`.
    /// For `outer_group_uuid == Some(_)`: extra top-level groupable UUIDs for `DesignBlockExtend`.
    pub member_uuids: Vec<String>,
    /// Non-blocking warnings to show the user before writing (e.g. embedded files / dropped children).
    pub warnings: Vec<String>,
}

fn is_board_selection_item(key: &str) -> bool {
    !matches!(
        key,
        "" | "version"
            | "generator"
            | "generator_version"
            | "general"
            | "paper"
            | "title_block"
            | "layers"
            | "setup"
            | "net"
            | "net_class"
            | "net_chains"
            | "property"
            | "embedded_fonts"
            | "embedded_files"
            | "variants"
    )
}

fn collect_board_used_nets(
    node: &super::sexpr::Sexpr,
    used_codes: &mut std::collections::HashSet<String>,
    used_names: &mut std::collections::HashSet<String>,
) {
    match node.key() {
        "net" => {
            let a0 = node.arg(0);
            if node.items().len() >= 3 {
                // `(net <code> "<name>")`
                used_codes.insert(a0);
                let a1 = node.arg(1);
                if !a1.is_empty() {
                    used_names.insert(a1);
                }
            } else if !a0.is_empty() {
                if a0.bytes().all(|b| b.is_ascii_digit()) {
                    used_codes.insert(a0);
                } else {
                    used_names.insert(a0);
                }
            }
        }
        "net_name" => {
            let a0 = node.arg(0);
            if !a0.is_empty() {
                used_names.insert(a0);
            }
        }
        _ => {
            for child in node.items().iter().skip(1) {
                if matches!(child, super::sexpr::Sexpr::List(_)) {
                    collect_board_used_nets(child, used_codes, used_names);
                }
            }
        }
    }
}

fn node_references_embedded_asset(node: &super::sexpr::Sexpr) -> bool {
    match node {
        super::sexpr::Sexpr::Atom(s) => s.contains("kicad-embed://"),
        super::sexpr::Sexpr::List(items) => items.iter().any(node_references_embedded_asset),
    }
}

/// Shared container index & exact leaf-set matcher used by both Step 4b (`prepare_selection_board`)
/// and Step 5a (`find_single_selected_linked_group`), ensuring both commands always agree on which
/// single `(group ...)` or `(generated ...)` container a leaf (or group-UUID) selection represents.
pub(crate) struct ContainerIndex<'a> {
    by_uuid: std::collections::HashMap<String, &'a super::sexpr::Sexpr>,
    /// Container UUID -> `(node, is_generator)` for every `(group ...)` and `(generated ...)`.
    pub(crate) containers: std::collections::HashMap<String, (&'a super::sexpr::Sexpr, bool)>,
    pub(crate) parent_of: std::collections::HashMap<String, String>,
    pub(crate) forbidden: std::collections::HashSet<String>,
    pub(crate) leaves_by_group: std::collections::HashMap<String, std::collections::HashSet<String>>,
}

impl<'a> ContainerIndex<'a> {
    pub(crate) fn build(
        items: impl Iterator<Item = &'a super::sexpr::Sexpr>,
        entered_group_uuid: Option<&str>,
    ) -> Self {
        use std::collections::{HashMap, HashSet};
        let mut by_uuid: HashMap<String, &'a super::sexpr::Sexpr> = HashMap::new();
        let mut containers: HashMap<String, (&'a super::sexpr::Sexpr, bool)> = HashMap::new();
        for item in items {
            if let Some(u) = sexpr_item_uuid(item) {
                if matches!(item.key(), "group" | "generated") {
                    containers.insert(u.clone(), (item, item.key() == "generated"));
                }
                by_uuid.insert(u, item);
            }
        }
        let mut parent_of: HashMap<String, String> = HashMap::new();
        for (gu, (gnode, _)) in &containers {
            for m in sexpr_group_members(gnode) {
                if by_uuid.contains_key(&m) {
                    parent_of.insert(m, gu.clone());
                }
            }
        }
        let mut forbidden: HashSet<String> = HashSet::new();
        if let Some(mut cur) = entered_group_uuid.filter(|s| !s.is_empty()).map(str::to_owned) {
            for _ in 0..=containers.len() {
                if !forbidden.insert(cur.clone()) {
                    break;
                }
                let Some(p) = parent_of.get(&cur) else {
                    break;
                };
                cur = p.clone();
            }
        }
        let leaves_of = |start: &str| -> HashSet<String> {
            let mut leaves = HashSet::new();
            let mut stack = vec![start.to_string()];
            let mut visited = HashSet::new();
            while let Some(cur) = stack.pop() {
                if !visited.insert(cur.clone()) {
                    continue;
                }
                if let Some((gnode, _)) = containers.get(&cur) {
                    for m in sexpr_group_members(gnode) {
                        if by_uuid.contains_key(&m) {
                            stack.push(m);
                        }
                    }
                } else if by_uuid.contains_key(&cur) {
                    leaves.insert(cur);
                }
            }
            leaves
        };
        let leaves_by_group: HashMap<String, HashSet<String>> = containers
            .keys()
            .map(|gu| (gu.clone(), leaves_of(gu)))
            .collect();
        Self {
            by_uuid,
            containers,
            parent_of,
            forbidden,
            leaves_by_group,
        }
    }

    pub(crate) fn expand_to_leaves(
        &self,
        selected_uuids: &[String],
    ) -> Result<std::collections::HashSet<String>, String> {
        use std::collections::HashSet;
        let mut sel_leaves: HashSet<String> = HashSet::new();
        for u in selected_uuids {
            if u.is_empty() {
                continue;
            }
            if !self.by_uuid.contains_key(u) {
                return Err(format!("Selected item '{u}' was not found in document."));
            }
            if let Some(ls) = self.leaves_by_group.get(u) {
                sel_leaves.extend(ls.iter().cloned());
            } else {
                sel_leaves.insert(u.clone());
            }
        }
        Ok(sel_leaves)
    }

    /// Return all ancestor container UUIDs of `u`.
    pub(crate) fn ancestors(&self, u: &str) -> std::collections::HashSet<String> {
        let mut out = std::collections::HashSet::new();
        let mut cur = u.to_string();
        for _ in 0..=self.containers.len() {
            let Some(p) = self.parent_of.get(&cur) else {
                break;
            };
            if !out.insert(p.clone()) {
                break;
            }
            cur = p.clone();
        }
        out
    }

    /// Outermost non-forbidden container whose visible leaf set equals `sel_leaves` exactly.
    fn outermost_exact(&self, sel_leaves: &std::collections::HashSet<String>) -> Option<String> {
        use std::collections::HashSet;
        if sel_leaves.is_empty() {
            return None;
        }
        let exact_matches: HashSet<String> = self
            .containers
            .keys()
            .filter(|gu| {
                !self.forbidden.contains(*gu)
                    && self
                        .leaves_by_group
                        .get(*gu)
                        .is_some_and(|ls| !ls.is_empty() && ls == sel_leaves)
            })
            .cloned()
            .collect();
        let mut top: Vec<String> = exact_matches
            .iter()
            .filter(|gu| self.parent_of.get(*gu).is_none_or(|p| !exact_matches.contains(p)))
            .cloned()
            .collect();
        top.sort();
        top.into_iter().next()
    }
}

/// Extract a standalone `(kicad_pcb ...)` from the selected top-level board UUIDs on `full_pcb_text`
/// (Step 4b: Save Selection as Design Block / Update Design Block from Selection, matching KiCad 17.4
/// `pcb_design_block_utils.cpp:239-665`).
///
/// - "One selected group" is defined as the outermost group (never `entered_group_uuid` or any of
///   its ancestors) whose visible leaf members equal `selected_uuids` exactly.
/// - Save (`allow_generator == false`) strips ONLY a single `(group ...)` — a single selected
///   `(generated ...)` is kept and wrapped in a new outer group.
/// - Update (`allow_generator == true`, `target_lib_id == Some(_)`) strips a single `(group ...)`
///   or `(generated ...)`, or the sole `(group ...)` linked to `target_lib_id` plus `extra_uuids`
///   (refusing `> 1` linked groups).
/// - Keeps board `version`, `generator`, `general`, `layers` (with user-renamed aliases), `setup`,
///   and used nets; omits `paper`, `title_block`, and board `embedded_files` (warning if selected
///   items reference `kicad-embed://` assets).
pub fn prepare_selection_board(
    full_pcb_text: &str,
    selected_uuids: &[String],
    entered_group_uuid: Option<&str>,
    target_lib_id: Option<&str>,
    allow_generator: bool,
    dropped_child_descriptions: &[String],
) -> Result<PreparedBoardSelection, String> {
    use super::sexpr::{Sexpr, list};
    use std::collections::{HashMap, HashSet};

    let tree = super::sexpr::parse(full_pcb_text)
        .map_err(|e| format!("Invalid board content: {e}"))?;
    if tree.key() != "kicad_pcb" {
        return Err("Active document is not a KiCad board.".into());
    }

    if selected_uuids.is_empty() {
        if !dropped_child_descriptions.is_empty() {
            return Err(format!(
                "Select board items (footprints, tracks, vias, zones, graphics) rather than individual footprint children ({}) to save as a design block.",
                dropped_child_descriptions.join(", ")
            ));
        }
        return Err("Please select some items to save as a design block.".into());
    }

    let mut ordered_items: Vec<(String, &Sexpr)> = Vec::new();
    for item in tree.items().iter().skip(1) {
        if !is_board_selection_item(item.key()) {
            continue;
        }
        if let Some(u) = sexpr_item_uuid(item) {
            ordered_items.push((u, item));
        }
    }

    let cidx = ContainerIndex::build(
        tree.items()
            .iter()
            .skip(1)
            .filter(|item| is_board_selection_item(item.key())),
        entered_group_uuid,
    );
    let sel_leaves = cidx.expand_to_leaves(selected_uuids).map_err(|_| {
        // Keep exact board-specific error wording for unknown selected UUIDs.
        let bad = selected_uuids
            .iter()
            .find(|u| !cidx.by_uuid.contains_key(*u))
            .map(String::as_str)
            .unwrap_or("");
        format!("Selected item '{bad}' was not found on the board.")
    })?;
    if sel_leaves.is_empty() {
        return Err("Please select some items to save as a design block.".into());
    }

    let by_uuid = &cidx.by_uuid;
    let groups = &cidx.containers;
    let parent_of = &cidx.parent_of;
    let forbidden = &cidx.forbidden;
    let leaves_by_group = &cidx.leaves_by_group;

    // 1. Check for exact single-group match: outermost non-forbidden group whose leaves == sel_leaves.
    let outermost_exact: Option<String> = cidx.outermost_exact(&sel_leaves);

    // Helper: promote a subset of leaves to topmost completely covered non-forbidden groups + bare leaves.
    let reduce_subset = |subset: &HashSet<String>, extra_forbid: &HashSet<String>| -> Vec<String> {
        let covered: HashSet<String> = groups
            .keys()
            .filter(|gu| {
                !forbidden.contains(*gu)
                    && !extra_forbid.contains(*gu)
                    && leaves_by_group
                        .get(*gu)
                        .is_some_and(|ls| !ls.is_empty() && ls.is_subset(subset))
            })
            .cloned()
            .collect();
        let top_groups: Vec<String> = covered
            .iter()
            .filter(|gu| parent_of.get(*gu).is_none_or(|p| !covered.contains(p)))
            .cloned()
            .collect();
        let mut claimed_leaves: HashSet<String> = HashSet::new();
        for tg in &top_groups {
            if let Some(ls) = leaves_by_group.get(tg) {
                claimed_leaves.extend(ls.iter().cloned());
            }
        }
        let mut out = top_groups;
        for u in subset {
            if !claimed_leaves.contains(u) {
                out.push(u.clone());
            }
        }
        out.sort();
        out.dedup();
        out
    };

    let mut outer_group_uuid: Option<String> = None;
    let mut outer_is_generator = false;
    let mut outer_group_has_link = false;
    let mut default_name: Option<String> = None;
    let mut save_roots: Vec<String> = Vec::new();
    let mut member_uuids: Vec<String> = Vec::new();

    if let Some(ref gu) = outermost_exact {
        let (gnode, is_gen) = groups[gu];
        if !is_gen || allow_generator {
            outer_group_uuid = Some(gu.clone());
            outer_is_generator = is_gen;
            let link = gnode.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
            outer_group_has_link = !link.is_empty();
            let gname = gnode.arg(0);
            if !is_gen && !gname.is_empty() {
                default_name = Some(gname);
            }
            // Strip outer group: save its direct children (keeping inner groups intact).
            for m in sexpr_group_members(gnode) {
                if by_uuid.contains_key(&m) {
                    save_roots.push(m);
                }
            }
        } else {
            // Save Selection with a single PCB_GENERATOR: do NOT strip it; wrap it in a new outer group.
            save_roots.push(gu.clone());
            member_uuids.push(gu.clone());
        }
    } else if let Some(target_lid) = target_lib_id {
        // Update from Selection: check for a sole group linked to `target_lid` whose leaves are in `sel_leaves`.
        let linked: Vec<String> = groups
            .iter()
            .filter(|(gu, (gnode, is_gen))| {
                !*is_gen
                    && !forbidden.contains(*gu)
                    && gnode
                        .get("lib_id")
                        .is_some_and(|n| n.arg(0) == target_lid)
                    && leaves_by_group
                        .get(*gu)
                        .is_some_and(|ls| !ls.is_empty() && ls.is_subset(&sel_leaves))
            })
            .map(|(gu, _)| gu.clone())
            .collect();
        let top_linked: Vec<String> = linked
            .iter()
            .filter(|gu| parent_of.get(*gu).is_none_or(|p| !linked.contains(p)))
            .cloned()
            .collect();
        if top_linked.len() > 1 {
            return Err(
                "The selection contains more than one group linked to this design block.".into(),
            );
        }
        if let Some(gu) = top_linked.into_iter().next() {
            let (gnode, _) = groups[&gu];
            outer_group_uuid = Some(gu.clone());
            outer_group_has_link = true;
            for m in sexpr_group_members(gnode) {
                if by_uuid.contains_key(&m) {
                    save_roots.push(m);
                }
            }
            let own_leaves = &leaves_by_group[&gu];
            let extra_leaves: HashSet<String> = sel_leaves.difference(own_leaves).cloned().collect();
            let mut extra_forbid = HashSet::new();
            extra_forbid.insert(gu.clone());
            let extras = reduce_subset(&extra_leaves, &extra_forbid);
            save_roots.extend(extras.iter().cloned());
            member_uuids = extras;
        } else {
            let reduced = reduce_subset(&sel_leaves, &HashSet::new());
            save_roots = reduced.clone();
            member_uuids = reduced;
        }
    } else {
        let reduced = reduce_subset(&sel_leaves, &HashSet::new());
        save_roots = reduced.clone();
        member_uuids = reduced;
    }

    // Expand `save_roots` recursively to collect every UUID to include in the output board
    // (keeping inner groups and all their children).
    let mut include_uuids: HashSet<String> = HashSet::new();
    let mut stack = save_roots;
    while let Some(u) = stack.pop() {
        if !include_uuids.insert(u.clone()) {
            continue;
        }
        if let Some((gnode, _)) = groups.get(&u) {
            for m in sexpr_group_members(gnode) {
                if by_uuid.contains_key(&m) {
                    stack.push(m);
                }
            }
        }
    }

    // Collect selected items in original board order and scan nets / embedded-asset references.
    let mut selected_nodes: Vec<Sexpr> = Vec::new();
    let mut used_codes: HashSet<String> = HashSet::new();
    let mut used_names: HashSet<String> = HashSet::new();
    let mut references_embedded = false;
    for (u, node) in &ordered_items {
        if include_uuids.contains(u) {
            collect_board_used_nets(node, &mut used_codes, &mut used_names);
            if node_references_embedded_asset(node) {
                references_embedded = true;
            }
            selected_nodes.push((*node).clone());
        }
    }

    // Build standalone `(kicad_pcb ...)`: version, generator, general, layers, setup, used nets, items.
    // Deliberately omits `paper`, `title_block`, and `embedded_files` (matching 17.4 `saveSelectionToDesignBlock`).
    let mut root_children: Vec<Sexpr> = Vec::new();
    for header in ["version", "generator", "generator_version", "general", "layers", "setup"] {
        if let Some(node) = tree.get(header) {
            root_children.push(node.clone());
        }
    }
    // Preserve legacy top-level `(net <code> "<name>")` declarations only if the source board has them
    // (KiCad 10 named-net boards omit the top-level net table).
    let legacy_nets: Vec<&Sexpr> = tree.all("net").collect();
    if !legacy_nets.is_empty() {
        for net in legacy_nets {
            let code = net.arg(0);
            let nname = net.arg(1);
            if code == "0" || used_codes.contains(&code) || (!nname.is_empty() && used_names.contains(&nname)) {
                root_children.push(net.clone());
            }
        }
    }
    root_children.extend(selected_nodes);

    let board_text = list("kicad_pcb", root_children).to_file();

    let mut warnings = Vec::new();
    if !dropped_child_descriptions.is_empty() {
        warnings.push(format!(
            "Footprint children left out of design block: {}.",
            dropped_child_descriptions.join(", ")
        ));
    }
    if references_embedded {
        warnings.push(
            "Selected items reference embedded files (3D models, fonts, or images) that are not copied into the design block."
                .into(),
        );
    }

    Ok(PreparedBoardSelection {
        board_text,
        default_name,
        outer_group_uuid,
        outer_is_generator,
        outer_group_has_link,
        member_uuids,
        warnings,
    })
}

/// A selected `(group ...)` that carries a `(lib_id "Lib:Block")` link to a design block
/// (Step 5a: `placeLinkedDesignBlock`, `saveToLinkedDesignBlock`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SelectedLinkedGroup {
    pub uuid: String,
    pub name: String,
    pub lib_id: String,
}

/// Split a KiCad design-block `lib_id` (`"Library:BlockName"`) into `(lib_name, block_name)`.
pub fn parse_design_block_lib_id(lib_id: &str) -> Option<(&str, &str)> {
    let (lib, block) = lib_id.split_once(':')?;
    if lib.is_empty() || block.is_empty() {
        return None;
    }
    Some((lib, block))
}

/// Look up a design block in `catalog` by its exact `lib_id` (`"Library:BlockName"`).
/// Uses exact matching (`DesignBlockCatalog::find`) so a missing block never silently resolves to
/// a different block whose name differs only in letter case.
pub fn find_entry_by_lib_id<'a>(
    catalog: &'a super::design_block_io::DesignBlockCatalog,
    lib_id: &str,
) -> Option<&'a DesignBlockEntry> {
    let (lib_name, block_name) = parse_design_block_lib_id(lib_id)?;
    catalog.find(lib_name, block_name)
}

/// Resolve Blood's leaf-based (or direct group-UUID) selection in either a schematic (`kicad_sch`)
/// or board (`kicad_pcb`) to a single selected group linked to a design block.
///
/// Shares `ContainerIndex::outermost_exact` with `prepare_selection_board` (Step 4b):
/// - Both `(group ...)` and `(generated ...)` (e.g. tuning patterns) act as containers, and
///   nested empty groups / dead member UUIDs contribute zero leaves so they never block matching.
/// - `entered_group_uuid` and its ancestors are forbidden from matching so entering an outer
///   linked group lets the user target an inner linked group.
/// - Requires the selection's exact visible leaf set to equal the outermost non-forbidden
///   container's leaf set. A `(generated ...)` itself stays unlinked.
pub fn find_single_selected_linked_group(
    doc_text: &str,
    selected_uuids: &[String],
    entered_group_uuid: Option<&str>,
) -> Result<SelectedLinkedGroup, String> {
    if selected_uuids.is_empty() {
        return Err("Select a single group linked to a design block.".into());
    }
    let root = super::sexpr::parse(doc_text)
        .map_err(|e| format!("Cannot parse document S-expression: {e}"))?;

    let cidx = ContainerIndex::build(root.items().iter().skip(1), entered_group_uuid);
    let sel_leaves = cidx
        .expand_to_leaves(selected_uuids)
        .map_err(|_| "Select a single group linked to a design block.".to_string())?;
    let Some(g_uuid) = cidx.outermost_exact(&sel_leaves) else {
        return Err("Select a single group linked to a design block.".into());
    };
    let (node, is_generator) = cidx.containers.get(&g_uuid).unwrap();
    if *is_generator {
        return Err("The selected group is not linked to a design block.".into());
    }
    let name = node.arg(0);
    let lib_id = node.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
    if lib_id.trim().is_empty() {
        return Err("The selected group is not linked to a design block.".into());
    }
    Ok(SelectedLinkedGroup {
        uuid: g_uuid,
        name,
        lib_id,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_block(
        lib: &Path,
        name: &str,
        sch: Option<&str>,
        pcb: Option<&str>,
        json: Option<&str>,
    ) -> DesignBlockEntry {
        let dir = lib.join(format!("{name}.{BLOCK_EXT}"));
        fs::create_dir_all(&dir).unwrap();
        if let Some(s) = sch {
            fs::write(dir.join(format!("{name}.kicad_sch")), s).unwrap();
        }
        if let Some(p) = pcb {
            fs::write(dir.join(format!("{name}.kicad_pcb")), p).unwrap();
        }
        if let Some(j) = json {
            fs::write(dir.join(format!("{name}.json")), j).unwrap();
        }
        load_block_entry("TestLib", name, dir, false)
    }

    #[test]
    fn json_layout_matches_174_byte_for_byte() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(&lib, "SchOnly174", Some("(kicad_sch)"), None, None);

        let with_fields = format_design_block_json(
            &entry,
            "Tube amp sch only",
            "audio tube sch",
            &[
                ("Zeta".into(), "3".into()),
                ("Alpha".into(), "1".into()),
                ("Middle".into(), "2".into()),
            ],
        )
        .unwrap();
        let expected_174 = "{\n\"description\": \"Tube amp sch only\",\n\"keywords\": \"audio tube sch\",\n\"fields\": {\n\"Zeta\": \"3\",\n\"Alpha\": \"1\",\n\"Middle\": \"2\"\n}\n}";
        assert_eq!(with_fields, expected_174);

        let empty_fields =
            format_design_block_json(&entry, "Tube amp pcb only", "audio tube pcb", &[]).unwrap();
        let expected_empty = "{\n\"description\": \"Tube amp pcb only\",\n\"keywords\": \"audio tube pcb\",\n\"fields\": {}\n}";
        assert_eq!(empty_fields, expected_empty);
    }

    #[test]
    fn unknown_json_keys_and_non_string_values_preserved_without_duplication() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(
            &lib,
            "Custom",
            Some("(kicad_sch)"),
            None,
            Some(r#"{"description":42,"keywords":["a","b"],"fields":{"Count":7,"Label":"old"},"vendor_ext":{"v":1}}"#),
        );
        let stamp = BlockStamp::capture(&entry);
        let req = EditBlockRequest {
            new_name: "Custom".into(),
            description: String::new(),
            keywords: String::new(),
            fields: vec![("Count".into(), "7".into()), ("Label".into(), "new".into())],
            allow_overwrite: false,
            replace_damaged: false,
        };
        save_block_properties(&lib, &entry, &req, &stamp).unwrap();
        let saved = fs::read_to_string(entry.metadata_path).unwrap();
        assert_eq!(saved.matches("\"description\"").count(), 1);
        assert_eq!(saved.matches("\"keywords\"").count(), 1);
        let parsed: JsonValue = serde_json::from_str(&saved).unwrap();
        assert_eq!(parsed["description"], JsonValue::from(42));
        assert_eq!(parsed["fields"]["Count"], JsonValue::from(7));
        assert_eq!(parsed["fields"]["Label"], JsonValue::from("new"));
        assert_eq!(parsed["vendor_ext"]["v"], JsonValue::from(1));
    }

    #[test]
    fn duplicate_fields_and_nameless_values_are_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(&lib, "F", Some("(kicad_sch)"), None, Some(r#"{"description":"d"}"#));
        let stamp = BlockStamp::capture(&entry);

        // Duplicate field name -> refused, no double key written.
        let dup_req = EditBlockRequest {
            new_name: "F".into(),
            description: "d".into(),
            keywords: String::new(),
            fields: vec![("Rev".into(), "1".into()), ("Rev".into(), "2".into())],
            allow_overwrite: false,
            replace_damaged: false,
        };
        assert!(matches!(
            save_block_properties(&lib, &entry, &dup_req, &stamp),
            Err(WriteError::InvalidFields(_))
        ));

        // Value with empty name -> refused, never silently dropped.
        let nameless_req = EditBlockRequest {
            new_name: "F".into(),
            description: "d".into(),
            keywords: String::new(),
            fields: vec![("".into(), "orphan".into())],
            allow_overwrite: false,
            replace_damaged: false,
        };
        assert!(matches!(
            save_block_properties(&lib, &entry, &nameless_req, &stamp),
            Err(WriteError::InvalidFields(_))
        ));

        // Completely empty row is ignored cleanly.
        let ok_req = EditBlockRequest {
            new_name: "F".into(),
            description: "d".into(),
            keywords: String::new(),
            fields: vec![("".into(), "".into()), ("Rev".into(), "1".into())],
            allow_overwrite: false,
            replace_damaged: false,
        };
        save_block_properties(&lib, &entry, &ok_req, &stamp).unwrap();
    }

    #[test]
    fn validate_block_name_rejects_paths_controls_and_windows_reserved_names() {
        for bad in [
            "", "   ", ".", "..", "a/b", "a\\b", "a:b", "a*b", "bad\nname", "lead ", " trail",
            "dot.", "CON", "nul", "COM1", "lpt9.txt", "aux",
        ] {
            assert!(validate_block_name(bad).is_err(), "expected err for {bad:?}");
        }
        for good in ["Reg5V", "LDO_3V3-Rev2", "Amp Stage (A)", "Block.v1", "Über", "Café"] {
            assert!(validate_block_name(good).is_ok(), "expected ok for {good:?}");
        }
    }

    #[test]
    fn rename_preserves_subfolders_symlinks_and_non_utf8_files() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(
            &lib,
            "Old",
            Some("(kicad_sch)"),
            Some("(kicad_pcb)"),
            Some(r#"{"description":"old"}"#),
        );
        // Subfolder with nested file
        let docs = entry.dir.join("docs");
        fs::create_dir_all(&docs).unwrap();
        fs::write(docs.join("calc.txt"), "Vout = 3.3V").unwrap();
        // Broken symlink on Unix; non-UTF-8 filename on Linux only (APFS refuses invalid UTF-8 with EILSEQ).
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/nonexistent/target", entry.dir.join("broken_link")).unwrap();
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            let raw_name = std::ffi::OsStr::from_bytes(b"notes_\xff_raw.txt");
            fs::write(entry.dir.join(raw_name), "raw bytes").unwrap();
        }

        let stamp = BlockStamp::capture(&entry);
        let req = EditBlockRequest {
            new_name: "New".into(),
            description: "moved".into(),
            keywords: "k".into(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        let out = save_block_properties(&lib, &entry, &req, &stamp).unwrap();
        assert!(out.renamed);
        assert!(!entry.dir.exists());
        assert_eq!(
            fs::read_to_string(out.final_dir.join("docs/calc.txt")).unwrap(),
            "Vout = 3.3V"
        );
        assert!(out.final_dir.join("New.kicad_sch").is_file());
        assert!(out.final_dir.join("New.kicad_pcb").is_file());
        assert!(!out.final_dir.join("Old.json").exists());
        #[cfg(unix)]
        {
            assert!(is_symlink_path(&out.final_dir.join("broken_link")));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::ffi::OsStrExt;
            let raw_name = std::ffi::OsStr::from_bytes(b"notes_\xff_raw.txt");
            assert_eq!(fs::read_to_string(out.final_dir.join(raw_name)).unwrap(), "raw bytes");
        }
    }

    #[test]
    fn rename_over_existing_block_lists_collisions_and_preserves_target_unknown_files() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let old = mk_block(&lib, "Old", Some("(kicad_sch old)"), None, Some(r#"{"description":"old"}"#));
        fs::write(old.dir.join("README.md"), "OLD readme").unwrap();
        fs::create_dir_all(old.dir.join("docs")).unwrap();
        fs::write(old.dir.join("docs/calc.txt"), "old calc").unwrap();

        let existing = mk_block(&lib, "New", Some("(kicad_sch target)"), None, Some(r#"{"description":"target"}"#));
        fs::write(existing.dir.join("README.md"), "TARGET readme").unwrap();
        fs::write(existing.dir.join("target_only.txt"), "keep me").unwrap();

        let stamp = BlockStamp::capture(&old);
        let req = EditBlockRequest {
            new_name: "New".into(),
            description: "overwritten".into(),
            keywords: String::new(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        // 1. Without allow_overwrite, error names colliding files including README.md.
        match save_block_properties(&lib, &old, &req, &stamp) {
            Err(WriteError::TargetExists(msg)) => {
                assert!(msg.contains("New.kicad_sch"), "msg={msg}");
                assert!(msg.contains("README.md"), "msg={msg}");
            }
            other => panic!("expected TargetExists, got {other:?}"),
        }

        // 2. With allow_overwrite, target's README.md is preserved as README.md.existing and Old's files + subfolder move cleanly.
        let req_ow = EditBlockRequest { allow_overwrite: true, ..req };
        let out = save_block_properties(&lib, &old, &req_ow, &stamp).unwrap();
        assert!(!old.dir.exists());
        assert_eq!(fs::read_to_string(out.final_dir.join("README.md")).unwrap(), "OLD readme");
        assert_eq!(fs::read_to_string(out.final_dir.join("README.md.existing")).unwrap(), "TARGET readme");
        assert_eq!(fs::read_to_string(out.final_dir.join("target_only.txt")).unwrap(), "keep me");
        assert_eq!(fs::read_to_string(out.final_dir.join("docs/calc.txt")).unwrap(), "old calc");
    }

    #[test]
    fn non_ascii_case_and_unicode_rename_does_not_lose_files() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(
            &lib,
            "Über",
            Some("(kicad_sch uber)"),
            Some("(kicad_pcb uber)"),
            Some(r#"{"description":"u"}"#),
        );
        fs::create_dir_all(entry.dir.join("docs")).unwrap();
        fs::write(entry.dir.join("docs/spec.txt"), "keep").unwrap();

        let stamp = BlockStamp::capture(&entry);
        let req = EditBlockRequest {
            new_name: "über".into(),
            description: "lower".into(),
            keywords: String::new(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        // Must NEVER return TargetExists or delete its own files on Windows, macOS, or Linux!
        let out = save_block_properties(&lib, &entry, &req, &stamp).unwrap();
        assert!(out.renamed);
        assert!(out.final_dir.join("über.kicad_sch").is_file());
        assert!(out.final_dir.join("über.kicad_pcb").is_file());
        assert_eq!(fs::read_to_string(out.final_dir.join("docs/spec.txt")).unwrap(), "keep");

        // Also test NFC -> NFD (`Café` -> `Cafe\u{0301}`)
        let nfc = mk_block(&lib, "Caf\u{00e9}", Some("(kicad_sch cafe)"), None, Some(r#"{"description":"c"}"#));
        let nfc_stamp = BlockStamp::capture(&nfc);
        let nfd_req = EditBlockRequest {
            new_name: "Cafe\u{0301}".into(),
            description: "nfd".into(),
            keywords: String::new(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        let nfd_out = save_block_properties(&lib, &nfc, &nfd_req, &nfc_stamp).unwrap();
        assert!(nfd_out.final_dir.join("Cafe\u{0301}.kicad_sch").is_file());
    }

    #[test]
    fn load_fresh_with_stamp_catches_changes_made_since_catalog_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let stale = mk_block(&lib, "Stage", Some("(kicad_sch)"), None, Some(r#"{"description":"v1"}"#));

        // External program updates description AND adds a board half after catalog scan.
        fs::write(stale.dir.join("Stage.json"), r#"{"description":"v2"}"#).unwrap();
        fs::write(stale.dir.join("Stage.kicad_pcb"), "(kicad_pcb)").unwrap();

        let (fresh, stamp) = load_fresh_with_stamp(&stale).unwrap();
        assert_eq!(fresh.description, "v2");
        assert!(fresh.has_board());
        assert!(stamp.matches(&fresh));

        // Another edit AFTER opening is detected by stamp.matches()!
        fs::write(fresh.dir.join("extra.txt"), "added later").unwrap();
        assert!(!stamp.matches(&fresh));
    }

    #[test]
    fn load_fresh_with_stamp_retries_and_errors_on_change_between_load_and_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(&lib, "Live", Some("(kicad_sch)"), None, Some(r#"{"description":"v0"}"#));

        // Transient change on attempt 0 only -> attempt 1 succeeds with the new text!
        let dir_cl = entry.dir.clone();
        let (fresh, stamp) = load_fresh_with_stamp_with_hook(&entry, move |attempt| {
            if attempt == 0 {
                fs::write(dir_cl.join("Live.json"), r#"{"description":"v1"}"#).unwrap();
            }
        })
        .unwrap();
        assert_eq!(fresh.description, "v1");
        assert!(stamp.matches(&fresh));

        // Continuous change on every attempt -> returns Err instead of mismatched entry+stamp.
        let dir_cl2 = entry.dir.clone();
        let err = load_fresh_with_stamp_with_hook(&entry, move |attempt| {
            fs::write(
                dir_cl2.join("Live.json"),
                format!(r#"{{"description":"churn_{attempt}"}}"#),
            )
            .unwrap();
        })
        .unwrap_err();
        assert!(err.contains("changed on disk while reading it"), "err={err}");
    }

    #[test]
    fn unknown_files_named_like_target_halves_are_preserved_in_both_paths_and_restored_on_rollback() {
        // 1a. In-place rename (New does not exist), Old has unknown New.kicad_sch, New.kicad_pcb, New.json.
        {
            let tmp = tempfile::tempdir().unwrap();
            let lib = tmp.path().join("Lib.kicad_blocks");
            fs::create_dir_all(&lib).unwrap();
            let old = mk_block(
                &lib,
                "Old",
                Some("(kicad_sch real_old)"),
                Some("(kicad_pcb real_old)"),
                Some(r#"{"description":"old"}"#),
            );
            fs::write(old.dir.join("New.kicad_sch"), "unknown sch inside Old").unwrap();
            fs::write(old.dir.join("New.kicad_pcb"), "unknown pcb inside Old").unwrap();
            fs::write(old.dir.join("New.json"), "unknown json inside Old").unwrap();
            let stamp = BlockStamp::capture(&old);
            let req = EditBlockRequest {
                new_name: "New".into(),
                description: "renamed".into(),
                keywords: String::new(),
                fields: vec![],
                allow_overwrite: false,
                replace_damaged: false,
            };

            // First inject failure at write_metadata -> full rollback restores all 3 colliding files to original names & bytes!
            let err = save_block_properties_with_hook(&lib, &old, &req, &stamp, |step| {
                if step == "write_metadata" {
                    Err("injected write_metadata".into())
                } else {
                    Ok(())
                }
            })
            .unwrap_err();
            assert!(err.message().contains("nothing was changed"), "msg={}", err.message());
            assert!(!err.message().contains("already written:"), "msg={}", err.message());
            assert_eq!(fs::read_to_string(old.dir.join("New.kicad_sch")).unwrap(), "unknown sch inside Old");
            assert_eq!(fs::read_to_string(old.dir.join("New.kicad_pcb")).unwrap(), "unknown pcb inside Old");
            assert_eq!(fs::read_to_string(old.dir.join("New.json")).unwrap(), "unknown json inside Old");
            assert_eq!(fs::read_to_string(old.dir.join("Old.kicad_sch")).unwrap(), "(kicad_sch real_old)");

            // Now succeed -> all 3 unknown files preserved as .existing, real halves moved to New.*.
            let out = save_block_properties(&lib, &old, &req, &stamp).unwrap();
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_sch")).unwrap(), "(kicad_sch real_old)");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_pcb")).unwrap(), "(kicad_pcb real_old)");
            assert!(fs::read_to_string(out.final_dir.join("New.json")).unwrap().contains("\"renamed\""));
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_sch.existing")).unwrap(), "unknown sch inside Old");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_pcb.existing")).unwrap(), "unknown pcb inside Old");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.json.existing")).unwrap(), "unknown json inside Old");
        }

        // 1b. Overwrite rename (New already exists), Old ALSO has unknown New.{kicad_sch,kicad_pcb,json}.
        {
            let tmp = tempfile::tempdir().unwrap();
            let lib = tmp.path().join("Lib.kicad_blocks");
            fs::create_dir_all(&lib).unwrap();
            let old = mk_block(
                &lib,
                "Old",
                Some("(kicad_sch real_old)"),
                Some("(kicad_pcb real_old)"),
                Some(r#"{"description":"old"}"#),
            );
            fs::write(old.dir.join("New.kicad_sch"), "unknown sch from Old").unwrap();
            fs::write(old.dir.join("New.kicad_pcb"), "unknown pcb from Old").unwrap();
            fs::write(old.dir.join("New.json"), "unknown json from Old").unwrap();
            let _target = mk_block(
                &lib,
                "New",
                Some("(kicad_sch target)"),
                Some("(kicad_pcb target)"),
                Some(r#"{"description":"target"}"#),
            );
            let stamp = BlockStamp::capture(&old);
            let req = EditBlockRequest {
                new_name: "New".into(),
                description: "overwritten".into(),
                keywords: String::new(),
                fields: vec![],
                allow_overwrite: true,
                replace_damaged: false,
            };
            let out = save_block_properties(&lib, &old, &req, &stamp).unwrap();
            assert!(!old.dir.exists());
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_sch")).unwrap(), "(kicad_sch real_old)");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_pcb")).unwrap(), "(kicad_pcb real_old)");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_sch.existing")).unwrap(), "unknown sch from Old");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_pcb.existing")).unwrap(), "unknown pcb from Old");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.json.existing")).unwrap(), "unknown json from Old");
        }
    }

    #[test]
    fn case_and_unicode_variant_unknown_files_survive_overwrite_on_every_filesystem() {
        // 1. ASCII + non-ASCII case variants (`new.kicad_sch`, `über.kicad_pcb`) inside Old when overwriting `New` / `Über`.
        {
            let tmp = tempfile::tempdir().unwrap();
            let lib = tmp.path().join("Lib.kicad_blocks");
            fs::create_dir_all(&lib).unwrap();
            let old = mk_block(
                &lib,
                "Old",
                Some("(kicad_sch real_old)"),
                Some("(kicad_pcb real_old)"),
                Some(r#"{"description":"old"}"#),
            );
            fs::write(old.dir.join("über.kicad_sch"), "unknown lower uber sch").unwrap();
            fs::write(old.dir.join("ÜBER.kicad_pcb"), "unknown upper uber pcb").unwrap();
            let _target = mk_block(
                &lib,
                "Über",
                Some("(kicad_sch target)"),
                Some("(kicad_pcb target)"),
                Some(r#"{"description":"target"}"#),
            );
            let stamp = BlockStamp::capture(&old);
            let req = EditBlockRequest {
                new_name: "Über".into(),
                description: "overwritten".into(),
                keywords: String::new(),
                fields: vec![],
                allow_overwrite: false,
                replace_damaged: false,
            };
            // Confirmation must state the source's file is kept as .existing (not target's).
            let msg = save_block_properties(&lib, &old, &req, &stamp).unwrap_err().message();
            assert!(msg.contains("über.kicad_sch from Old (kept as .existing)"), "msg={msg}");

            let out = save_block_properties(&lib, &old, &EditBlockRequest { allow_overwrite: true, ..req }, &stamp).unwrap();
            assert_eq!(fs::read_to_string(out.final_dir.join("Über.kicad_sch")).unwrap(), "(kicad_sch real_old)");
            assert_eq!(fs::read_to_string(out.final_dir.join("Über.kicad_pcb")).unwrap(), "(kicad_pcb real_old)");
            assert_eq!(fs::read_to_string(out.final_dir.join("über.kicad_sch.existing")).unwrap(), "unknown lower uber sch");
            assert_eq!(fs::read_to_string(out.final_dir.join("ÜBER.kicad_pcb.existing")).unwrap(), "unknown upper uber pcb");
        }

        // 2. NFC/NFD variant (`Cafe\u{0301}.kicad_sch` inside Old when overwriting `Caf\u{00e9}`) —
        //    proves APFS aliasing cannot overwrite the source's unknown file via `preserve_aliased_extra`.
        {
            let tmp = tempfile::tempdir().unwrap();
            let lib = tmp.path().join("Lib.kicad_blocks");
            fs::create_dir_all(&lib).unwrap();
            let old = mk_block(
                &lib,
                "Old",
                Some("(kicad_sch real_old)"),
                None,
                Some(r#"{"description":"old"}"#),
            );
            fs::write(old.dir.join("Cafe\u{0301}.kicad_sch"), "unknown nfd cafe").unwrap();
            let _target = mk_block(
                &lib,
                "Caf\u{00e9}",
                Some("(kicad_sch target)"),
                None,
                Some(r#"{"description":"target"}"#),
            );
            let stamp = BlockStamp::capture(&old);
            let req = EditBlockRequest {
                new_name: "Caf\u{00e9}".into(),
                description: "overwritten".into(),
                keywords: String::new(),
                fields: vec![],
                allow_overwrite: true,
                replace_damaged: false,
            };
            let out = save_block_properties(&lib, &old, &req, &stamp).unwrap();
            let block_sch = out.final_dir.join("Caf\u{00e9}.kicad_sch");
            assert_eq!(fs::read_to_string(&block_sch).unwrap(), "(kicad_sch real_old)");

            // Read every file in the resulting folder and verify exact preserved contents.
            let mut nfd_hits = 0usize;
            let mut target_hits = 0usize;
            for ent in fs::read_dir(&out.final_dir).unwrap() {
                let p = ent.unwrap().path();
                if !p.is_file() || same_dir(&p, &block_sch) {
                    continue;
                }
                let text = fs::read_to_string(&p).unwrap_or_default();
                if text == "unknown nfd cafe" {
                    nfd_hits += 1;
                } else if text == "(kicad_sch target)" {
                    target_hits += 1;
                }
            }
            assert_eq!(nfd_hits, 1, "source's unknown NFD file must survive in exactly one file");

            // Probe whether this filesystem normalizes NFC/NFD (e.g. APFS); if so, target's old
            // half must also have been preserved under .existing before the NFD copy landed.
            let probe_nfc = tmp.path().join("probe_caf\u{00e9}");
            let probe_nfd = tmp.path().join("probe_cafe\u{0301}");
            fs::write(&probe_nfc, "p").unwrap();
            if same_dir(&probe_nfc, &probe_nfd) {
                assert_eq!(
                    target_hits, 1,
                    "on NFC/NFD-aliasing filesystems (APFS), target's old contents must also be preserved"
                );
            }
        }
    }

    #[test]
    fn overwrite_never_leaves_mixed_block_in_either_direction() {
        // Direction 1: Source has SCH only, Target has SCH + PCB -> Target's PCB moved to .existing.
        {
            let tmp = tempfile::tempdir().unwrap();
            let lib = tmp.path().join("Lib.kicad_blocks");
            fs::create_dir_all(&lib).unwrap();
            let old = mk_block(&lib, "Old", Some("(kicad_sch old)"), None, Some(r#"{"description":"old"}"#));
            let _new = mk_block(
                &lib,
                "New",
                Some("(kicad_sch target)"),
                Some("(kicad_pcb target)"),
                Some(r#"{"description":"target"}"#),
            );
            let stamp = BlockStamp::capture(&old);
            let req = EditBlockRequest {
                new_name: "New".into(),
                description: "sch only".into(),
                keywords: String::new(),
                fields: vec![],
                allow_overwrite: false,
                replace_damaged: false,
            };
            let msg = save_block_properties(&lib, &old, &req, &stamp).unwrap_err().message();
            assert!(msg.contains("New.kicad_pcb (moved to .existing; source has no board)"), "msg={msg}");

            let out = save_block_properties(&lib, &old, &EditBlockRequest { allow_overwrite: true, ..req }, &stamp).unwrap();
            assert!(out.final_dir.join("New.kicad_sch").is_file());
            assert!(!out.final_dir.join("New.kicad_pcb").exists(), "must not keep target's old board");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_pcb.existing")).unwrap(), "(kicad_pcb target)");
        }

        // Direction 2: Source has PCB only, Target has SCH + PCB -> Target's SCH moved to .existing.
        {
            let tmp = tempfile::tempdir().unwrap();
            let lib = tmp.path().join("Lib.kicad_blocks");
            fs::create_dir_all(&lib).unwrap();
            let old = mk_block(&lib, "Old", None, Some("(kicad_pcb old)"), Some(r#"{"description":"old"}"#));
            let _new = mk_block(
                &lib,
                "New",
                Some("(kicad_sch target)"),
                Some("(kicad_pcb target)"),
                Some(r#"{"description":"target"}"#),
            );
            let stamp = BlockStamp::capture(&old);
            let req = EditBlockRequest {
                new_name: "New".into(),
                description: "pcb only".into(),
                keywords: String::new(),
                fields: vec![],
                allow_overwrite: false,
                replace_damaged: false,
            };
            let msg = save_block_properties(&lib, &old, &req, &stamp).unwrap_err().message();
            assert!(msg.contains("New.kicad_sch (moved to .existing; source has no schematic)"), "msg={msg}");

            let out = save_block_properties(&lib, &old, &EditBlockRequest { allow_overwrite: true, ..req }, &stamp).unwrap();
            assert!(out.final_dir.join("New.kicad_pcb").is_file());
            assert!(!out.final_dir.join("New.kicad_sch").exists(), "must not keep target's old schematic");
            assert_eq!(fs::read_to_string(out.final_dir.join("New.kicad_sch.existing")).unwrap(), "(kicad_sch target)");
        }
    }

    #[test]
    fn damaged_metadata_rename_rollback_removes_created_bak_and_reports_nothing_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let old = mk_block(&lib, "Broken", Some("(kicad_sch)"), None, Some("{bad json"));
        let stamp = BlockStamp::capture(&old);

        let before_entries: Vec<OsString> = {
            let mut v: Vec<_> = fs::read_dir(&old.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
            v.sort();
            v
        };

        let req = EditBlockRequest {
            new_name: "Fixed".into(),
            description: "ok".into(),
            keywords: String::new(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: true,
        };
        let err = save_block_properties_with_hook(&lib, &old, &req, &stamp, |step| {
            if step == "write_metadata" {
                Err("disk full".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        let msg = err.message();
        assert!(msg.contains("nothing was changed"), "msg={msg}");
        assert!(!msg.contains("already written:"), "msg={msg}");
        assert!(!lib.join("Fixed.kicad_block").exists());

        let after_entries: Vec<OsString> = {
            let mut v: Vec<_> = fs::read_dir(&old.dir).unwrap().map(|e| e.unwrap().file_name()).collect();
            v.sort();
            v
        };
        assert_eq!(after_entries, before_entries, "New.json.bak must be removed on rollback");
        assert_eq!(fs::read_to_string(old.dir.join("Broken.json")).unwrap(), "{bad json");
    }

    #[test]
    fn overwrite_retry_after_failure_does_not_create_duplicate_existing_files() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let old = mk_block(&lib, "Old", Some("(kicad_sch old)"), None, Some(r#"{"description":"old"}"#));
        fs::write(old.dir.join("README.md"), "OLD readme").unwrap();
        let target = mk_block(&lib, "New", Some("(kicad_sch target)"), None, Some(r#"{"description":"target"}"#));
        fs::write(target.dir.join("README.md"), "TARGET readme").unwrap();

        let stamp = BlockStamp::capture(&old);
        let req = EditBlockRequest {
            new_name: "New".into(),
            description: "moved".into(),
            keywords: String::new(),
            fields: vec![],
            allow_overwrite: true,
            replace_damaged: false,
        };
        // First attempt fails at copy_sch after README.md was copied & target's README.md moved to .existing.
        assert!(save_block_properties_with_hook(&lib, &old, &req, &stamp, |s| {
            if s == "copy_sch" { Err("transient".into()) } else { Ok(()) }
        }).is_err());

        // Retry succeeds without creating README.md.existing.1!
        let out = save_block_properties(&lib, &old, &req, &stamp).unwrap();
        assert!(!out.final_dir.join("README.md.existing.1").exists());
        assert_eq!(fs::read_to_string(out.final_dir.join("README.md")).unwrap(), "OLD readme");
        assert_eq!(fs::read_to_string(out.final_dir.join("README.md.existing")).unwrap(), "TARGET readme");
    }

    #[test]
    fn mid_rename_error_rolls_back_folder_and_inner_files() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(
            &lib,
            "Amp",
            Some("(kicad_sch)"),
            Some("(kicad_pcb)"),
            Some(r#"{"description":"a"}"#),
        );
        let stamp = BlockStamp::capture(&entry);

        // Inject failure after renaming the folder and schematic, right before renaming pcb!
        for target_name in ["AMP", "AmpRenamed"] {
            let req = EditBlockRequest {
                new_name: target_name.into(),
                description: "b".into(),
                keywords: String::new(),
                fields: vec![],
                allow_overwrite: false,
                replace_damaged: false,
            };
            let res = save_block_properties_with_hook(&lib, &entry, &req, &stamp, |step| {
                if step == "rename_pcb" {
                    Err("injected failure at rename_pcb".into())
                } else {
                    Ok(())
                }
            });
            assert!(matches!(res, Err(WriteError::Io { .. })));
            // Block MUST be rolled back cleanly to Amp.kicad_block with Amp.kicad_sch & Amp.kicad_pcb intact!
            assert!(lib.join("Amp.kicad_block/Amp.kicad_sch").is_file());
            assert!(lib.join("Amp.kicad_block/Amp.kicad_pcb").is_file());
            assert!(lib.join("Amp.kicad_block/Amp.json").is_file());
        }
    }

    #[cfg(unix)]
    #[test]
    fn read_only_library_refuses_edit_rename_and_delete() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("RO.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(&lib, "Reg", Some("(kicad_sch)"), None, Some(r#"{"description":"d"}"#));
        let stamp = BlockStamp::capture(&entry);

        fs::set_permissions(&entry.dir, fs::Permissions::from_mode(0o555)).unwrap();
        fs::set_permissions(&lib, fs::Permissions::from_mode(0o555)).unwrap();

        let edit_req = EditBlockRequest {
            new_name: "Reg".into(),
            description: "new".into(),
            keywords: String::new(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        assert!(matches!(
            save_block_properties(&lib, &entry, &edit_req, &stamp),
            Err(WriteError::Io { .. })
        ));

        let ren_req = EditBlockRequest {
            new_name: "Reg2".into(),
            ..edit_req
        };
        assert!(matches!(
            save_block_properties(&lib, &entry, &ren_req, &stamp),
            Err(WriteError::Io { .. })
        ));

        assert!(matches!(delete_block(&lib, &entry), Err(WriteError::Io { .. })));

        fs::set_permissions(&lib, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&entry.dir, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_block_refuses_edit_rename_and_delete() {
        let tmp = tempfile::tempdir().unwrap();
        let real_lib = tmp.path().join("Real.kicad_blocks");
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&real_lib).unwrap();
        fs::create_dir_all(&lib).unwrap();
        let real = mk_block(&real_lib, "Stage", Some("(kicad_sch)"), None, Some(r#"{"description":"real"}"#));
        let link = lib.join("Linked.kicad_block");
        std::os::unix::fs::symlink(&real.dir, &link).unwrap();

        let entry = load_block_entry("Lib", "Linked", link.clone(), true);
        let stamp = BlockStamp::capture(&entry);
        let req = EditBlockRequest {
            new_name: "Linked".into(),
            description: "hack".into(),
            keywords: String::new(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        assert!(matches!(
            save_block_properties(&lib, &entry, &req, &stamp),
            Err(WriteError::SymlinkRefused(_))
        ));
        assert!(matches!(
            delete_block(&lib, &entry),
            Err(WriteError::SymlinkRefused(_))
        ));
        assert!(real.dir.is_dir());
    }

    #[test]
    fn damaged_json_requires_confirm_and_backs_up_without_clobbering_earlier_bak() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(&lib, "Broken", Some("(kicad_sch)"), None, Some("{not valid json"));
        assert!(entry.metadata_error.is_some());
        let first_bak = entry.dir.join("Broken.json.bak");
        fs::write(&first_bak, "earlier backup").unwrap();

        let stamp = BlockStamp::capture(&entry);
        let req = EditBlockRequest {
            new_name: "Broken".into(),
            description: "fixed".into(),
            keywords: "k".into(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        assert!(matches!(
            save_block_properties(&lib, &entry, &req, &stamp),
            Err(WriteError::NeedsDamagedConfirm(_))
        ));
        assert_eq!(fs::read_to_string(&entry.metadata_path).unwrap(), "{not valid json");

        let req_ok = EditBlockRequest {
            replace_damaged: true,
            ..req
        };
        let out = save_block_properties(&lib, &entry, &req_ok, &stamp).unwrap();
        assert_eq!(fs::read_to_string(&first_bak).unwrap(), "earlier backup");
        let new_bak = out.backup_path.unwrap();
        assert_ne!(new_bak, first_bak);
        assert_eq!(fs::read_to_string(&new_bak).unwrap(), "{not valid json");
    }

    #[test]
    fn external_modification_detected_and_refuses_overwrite() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(&lib, "Shared", Some("(kicad_sch)"), None, Some(r#"{"description":"v1"}"#));
        let stamp = BlockStamp::capture(&entry);

        fs::write(&entry.metadata_path, r#"{"description":"v2 from other tool"}"#).unwrap();
        let req = EditBlockRequest {
            new_name: "Shared".into(),
            description: "my edit".into(),
            keywords: String::new(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        assert!(matches!(
            save_block_properties(&lib, &entry, &req, &stamp),
            Err(WriteError::ExternalConflict(_))
        ));
        assert!(fs::read_to_string(&entry.metadata_path)
            .unwrap()
            .contains("v2 from other tool"));
    }

    #[test]
    fn case_only_rename_preserves_unknown_files_and_renames_halves() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let entry = mk_block(
            &lib,
            "Amp",
            Some("(kicad_sch)"),
            Some("(kicad_pcb)"),
            Some(r#"{"description":"orig"}"#),
        );
        fs::write(entry.dir.join("notes.txt"), "keep me").unwrap();
        let stamp = BlockStamp::capture(&entry);
        let req = EditBlockRequest {
            new_name: "AMP".into(),
            description: "upper".into(),
            keywords: "audio".into(),
            fields: vec![],
            allow_overwrite: false,
            replace_damaged: false,
        };
        let out = save_block_properties(&lib, &entry, &req, &stamp).unwrap();
        assert!(out.renamed);
        assert!(out.final_dir.join("AMP.kicad_sch").is_file());
        assert!(out.final_dir.join("AMP.kicad_pcb").is_file());
        assert!(out.final_dir.join("AMP.json").is_file());
        assert_eq!(fs::read_to_string(out.final_dir.join("notes.txt")).unwrap(), "keep me");
    }

    #[test]
    fn fault_injection_on_overwrite_rename_reports_written_files_and_keeps_valid_block() {
        let steps = [
            "copy_extra:notes.txt",
            "copy_sch",
            "copy_pcb",
            "write_metadata",
            "remove_old_dir",
        ];
        for fail_at in steps {
            let tmp = tempfile::tempdir().unwrap();
            let lib = tmp.path().join("Lib.kicad_blocks");
            fs::create_dir_all(&lib).unwrap();
            let entry = mk_block(
                &lib,
                "Old",
                Some("(kicad_sch)"),
                Some("(kicad_pcb)"),
                Some(r#"{"description":"old"}"#),
            );
            let _existing = mk_block(&lib, "New", Some("(kicad_sch)"), None, Some(r#"{"description":"prev"}"#));
            fs::write(entry.dir.join("notes.txt"), "extra").unwrap();
            let stamp = BlockStamp::capture(&entry);
            let req = EditBlockRequest {
                new_name: "New".into(),
                description: "moved".into(),
                keywords: "k".into(),
                fields: vec![],
                allow_overwrite: true,
                replace_damaged: false,
            };
            let res = save_block_properties_with_hook(&lib, &entry, &req, &stamp, |s| {
                if s == fail_at {
                    Err(format!("injected failure at {s}"))
                } else {
                    Ok(())
                }
            });
            match res {
                Err(WriteError::Io { message, written_files }) => {
                    assert!(message.contains(fail_at));
                    let old_reloaded = load_block_entry("Lib", "Old", entry.dir.clone(), false);
                    assert!(old_reloaded.has_schematic() && old_reloaded.has_board());
                    if fail_at == "remove_old_dir" {
                        assert_eq!(written_files.len(), 4);
                        let new_reloaded =
                            load_block_entry("Lib", "New", lib.join("New.kicad_block"), false);
                        assert!(new_reloaded.has_schematic() && new_reloaded.has_board());
                        assert_eq!(new_reloaded.description, "moved");
                    }
                }
                other => panic!("expected Io error at {fail_at}, got {other:?}"),
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn file_permissions_keep_existing_and_follow_system_umask_for_new_files() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        // Compare a new file written by write_file_atomic against a plain fs::write under the same umask.
        let ref_file = tmp.path().join("ref.json");
        fs::write(&ref_file, b"{}").unwrap();
        let expected_umask_mode = fs::metadata(&ref_file).unwrap().permissions().mode() & 0o777;

        let new_file = tmp.path().join("new.json");
        write_file_atomic(&new_file, b"{}").unwrap();
        let mode = fs::metadata(&new_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, expected_umask_mode);

        // Existing custom mode (e.g. 0o660 for team group-writable folder) is preserved on rewrite.
        fs::set_permissions(&new_file, fs::Permissions::from_mode(0o660)).unwrap();
        write_file_atomic(&new_file, b"{\"a\":1}").unwrap();
        let kept = fs::metadata(&new_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(kept, 0o660);
    }

    #[test]
    fn safe_delete_removes_real_block_and_refuses_escape() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Lib.kicad_blocks");
        let outside = tmp.path().join("Outside.kicad_block");
        fs::create_dir_all(&lib).unwrap();
        fs::create_dir_all(&outside).unwrap();

        let escaped = load_block_entry("Lib", "Outside", outside.clone(), false);
        assert!(matches!(delete_block(&lib, &escaped), Err(WriteError::InvalidName(_))));
        assert!(outside.is_dir());

        let real = mk_block(&lib, "Victim", Some("(kicad_sch)"), None, Some(r#"{"description":"bye"}"#));
        delete_block(&lib, &real).unwrap();
        assert!(!real.dir.exists());
    }

    #[test]
    #[ignore = "set KICAD_174_BLOCKS_WRITABLE_DIR to a throwaway copy of a live 17.4 .kicad_blocks library"]
    fn edits_renames_and_deletes_copy_of_real_174_library() {
        let lib = PathBuf::from(
            std::env::var("KICAD_174_BLOCKS_WRITABLE_DIR")
                .expect("KICAD_174_BLOCKS_WRITABLE_DIR must point to a throwaway .kicad_blocks copy"),
        );
        let sch_dir = lib.join("SchOnly174.kicad_block");
        let orig_bytes = fs::read(sch_dir.join("SchOnly174.json")).unwrap();
        let sch = load_block_entry("From174", "SchOnly174", sch_dir.clone(), false);
        let stamp = BlockStamp::capture(&sch);
        let req = EditBlockRequest {
            new_name: sch.name.clone(),
            description: sch.description.clone(),
            keywords: sch.keywords.clone(),
            fields: sch.fields.clone(),
            allow_overwrite: false,
            replace_damaged: false,
        };
        save_block_properties(&lib, &sch, &req, &stamp).unwrap();
        let rewritten_bytes = fs::read(sch_dir.join("SchOnly174.json")).unwrap();
        assert_eq!(rewritten_bytes, orig_bytes);

        let both = load_block_entry("From174", "Both174", lib.join("Both174.kicad_block"), false);
        let both_stamp = BlockStamp::capture(&both);
        let rename_req = EditBlockRequest {
            new_name: "Both174Renamed".into(),
            description: "Renamed by Blood Step 1b".into(),
            keywords: "audio tube renamed".into(),
            fields: vec![("Rev".into(), "B".into()), ("Owner".into(), "Lab".into())],
            allow_overwrite: false,
            replace_damaged: false,
        };
        let out = save_block_properties(&lib, &both, &rename_req, &both_stamp).unwrap();
        assert!(out.renamed);
        assert!(!lib.join("Both174.kicad_block").exists());
        assert!(lib.join("Both174Renamed.kicad_block/Both174Renamed.kicad_sch").is_file());
        assert!(lib.join("Both174Renamed.kicad_block/Both174Renamed.kicad_pcb").is_file());
        assert!(lib.join("Both174Renamed.kicad_block/Both174Renamed.json").is_file());

        let pcb = load_block_entry("From174", "PcbOnly174", lib.join("PcbOnly174.kicad_block"), false);
        delete_block(&lib, &pcb).unwrap();
        assert!(!lib.join("PcbOnly174.kicad_block").exists());
    }

    #[test]
    fn save_schematic_design_block_creates_overwrites_preserves_pcb_and_unknown_json() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Demo.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();

        let sch1 = r#"(kicad_sch (version 20261130) (uuid "11111111-1111-4111-8111-111111111111"))"#;
        let sch2 = r#"(kicad_sch (version 20261130) (uuid "22222222-2222-4222-8222-222222222222"))"#;

        // 1. Nested sheet is refused before creating anything
        let nested = r#"(kicad_sch (version 20261130) (sheet (at 0 0) (size 10 10)))"#;
        let err = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib.clone(),
            lib_name: "Demo".into(),
            name: "Bad".into(),
            description: String::new(),
            keywords: String::new(),
            fields: vec![],
            schematic_text: nested.into(),
            is_update: false,
            allow_overwrite: false,
            replace_damaged: false,
            expected_stamp: None,
            ..Default::default()
        })
        .unwrap_err();
        assert!(err.message().contains("nested sheets"), "{}", err.message());
        assert!(!lib.join("Bad.kicad_block").exists());

        // 2. Save new block
        let out = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib.clone(),
            lib_name: "Demo".into(),
            name: "Filter".into(),
            description: "RC filter".into(),
            keywords: "rc lowpass".into(),
            fields: vec![("Author".into(), "Alex".into())],
            schematic_text: sch1.into(),
            is_update: false,
            allow_overwrite: false,
            replace_damaged: false,
            expected_stamp: None,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(fs::read_to_string(&out.sch_path).unwrap(), sch1);
        let j = fs::read_to_string(&out.json_path).unwrap();
        assert!(j.contains("\"description\": \"RC filter\""));
        assert!(j.contains("\"Author\": \"Alex\""));

        // Add .kicad_pcb, extra file, and unknown JSON key to the existing block
        let pcb_path = out.final_dir.join("Filter.kicad_pcb");
        let extra_path = out.final_dir.join("README.txt");
        fs::write(&pcb_path, "(kicad_pcb existing)").unwrap();
        fs::write(&extra_path, "keep me").unwrap();
        fs::write(
            &out.json_path,
            "{\n\"description\": \"RC filter\",\n\"keywords\": \"rc\",\n\"fields\": {\n\"Author\": \"Alex\",\n\"KeepMe\": \"Yes\"\n},\n\"custom_meta\": 42\n}",
        )
        .unwrap();

        // 3. Overwrite without allow_overwrite -> TargetExists
        let err = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib.clone(),
            lib_name: "Demo".into(),
            name: "Filter".into(),
            description: "Updated".into(),
            keywords: "rc".into(),
            fields: vec![("Author".into(), "Sam".into())],
            schematic_text: sch2.into(),
            is_update: false,
            allow_overwrite: false,
            replace_damaged: false,
            expected_stamp: None,
            ..Default::default()
        })
        .unwrap_err();
        assert!(matches!(err, WriteError::TargetExists(_)));

        // 4. Overwrite with allow_overwrite + fresh stamp preserves .kicad_pcb, README.txt, custom_meta
        let entry = load_block_entry("Demo", "Filter", out.final_dir.clone(), false);
        let (fresh, stamp) = load_fresh_with_stamp(&entry).unwrap();
        let merged = merge_sheet_fields_into_block(&fresh.fields, &[("Author".into(), "Sam".into())]);
        let out2 = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib.clone(),
            lib_name: "Demo".into(),
            name: "Filter".into(),
            description: "Updated".into(),
            keywords: "rc2".into(),
            fields: merged,
            schematic_text: sch2.into(),
            is_update: true,
            allow_overwrite: true,
            replace_damaged: false,
            expected_stamp: Some(stamp),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(fs::read_to_string(&out2.sch_path).unwrap(), sch2);
        assert_eq!(fs::read_to_string(&pcb_path).unwrap(), "(kicad_pcb existing)");
        assert_eq!(fs::read_to_string(&extra_path).unwrap(), "keep me");
        let j2 = fs::read_to_string(&out2.json_path).unwrap();
        assert!(j2.contains("\"Author\": \"Sam\""));
        assert!(j2.contains("\"KeepMe\": \"Yes\""));
        assert!(j2.contains("\"custom_meta\": 42"));
    }

    #[test]
    fn save_schematic_design_block_failure_rollback_and_stale_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Demo.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();
        let sch1 = r#"(kicad_sch (version 20261130) (uuid "11111111-1111-4111-8111-111111111111"))"#;
        let sch2 = r#"(kicad_sch (version 20261130) (uuid "22222222-2222-4222-8222-222222222222"))"#;

        // 1. Failure at WriteJson on a NEW block removes created .kicad_sch and folder completely
        let err = save_schematic_design_block_with_fault(
            &SaveSchBlockRequest {
                lib_dir: lib.clone(),
                lib_name: "Demo".into(),
                name: "NewFail".into(),
                description: String::new(),
                keywords: String::new(),
                fields: vec![],
                schematic_text: sch1.into(),
                is_update: false,
                allow_overwrite: false,
                replace_damaged: false,
                expected_stamp: None,
                ..Default::default()
            },
            Some(SaveBlockFault::WriteJson),
        )
        .unwrap_err();
        assert!(matches!(err, WriteError::Io { .. }));
        assert!(!lib.join("NewFail.kicad_block").exists());

        // 2. Failure at WriteJson on an EXISTING block restores old .kicad_sch byte-for-byte
        let ok = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib.clone(),
            lib_name: "Demo".into(),
            name: "Existing".into(),
            description: "v1".into(),
            keywords: String::new(),
            fields: vec![],
            schematic_text: sch1.into(),
            is_update: false,
            allow_overwrite: false,
            replace_damaged: false,
            expected_stamp: None,
            ..Default::default()
        })
        .unwrap();
        let before_sch = fs::read(&ok.sch_path).unwrap();
        let before_json = fs::read(&ok.json_path).unwrap();
        let entry = load_block_entry("Demo", "Existing", ok.final_dir.clone(), false);
        let (_, stamp) = load_fresh_with_stamp(&entry).unwrap();

        let err2 = save_schematic_design_block_with_fault(
            &SaveSchBlockRequest {
                lib_dir: lib.clone(),
                lib_name: "Demo".into(),
                name: "Existing".into(),
                description: "v2".into(),
                keywords: String::new(),
                fields: vec![],
                schematic_text: sch2.into(),
                is_update: true,
                allow_overwrite: true,
                replace_damaged: false,
                expected_stamp: Some(stamp.clone()),
                ..Default::default()
            },
            Some(SaveBlockFault::WriteJson),
        )
        .unwrap_err();
        assert!(matches!(err2, WriteError::Io { .. }));
        assert_eq!(fs::read(&ok.sch_path).unwrap(), before_sch);
        assert_eq!(fs::read(&ok.json_path).unwrap(), before_json);

        // 3. Stale stamp detected and refused without touching disk
        fs::write(&ok.sch_path, "(kicad_sch (version 20261130) (uuid \"external\"))").unwrap();
        let ext_bytes = fs::read(&ok.sch_path).unwrap();
        let err3 = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib.clone(),
            lib_name: "Demo".into(),
            name: "Existing".into(),
            description: "v3".into(),
            keywords: String::new(),
            fields: vec![],
            schematic_text: sch2.into(),
            is_update: true,
            allow_overwrite: true,
            replace_damaged: false,
            expected_stamp: Some(stamp),
            ..Default::default()
        })
        .unwrap_err();
        assert!(matches!(err3, WriteError::ExternalConflict(_)));
        assert_eq!(fs::read(&ok.sch_path).unwrap(), ext_bytes);
        assert_eq!(fs::read(&ok.json_path).unwrap(), before_json);

        // Helper: snapshot the entire library directory tree (relative paths -> bytes)
        fn snapshot_tree(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
            fn walk(base: &Path, cur: &Path, out: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) {
                for entry in fs::read_dir(cur).unwrap() {
                    let e = entry.unwrap();
                    let p = e.path();
                    let rel = p.strip_prefix(base).unwrap().to_path_buf();
                    if p.is_dir() {
                        out.insert(rel, Vec::new());
                        walk(base, &p, out);
                    } else {
                        out.insert(rel, fs::read(&p).unwrap());
                    }
                }
            }
            let mut out = std::collections::BTreeMap::new();
            walk(root, root, &mut out);
            out
        }

        // 4. Existing block with allow_overwrite=true but expected_stamp=None -> TargetExists
        let snap_before = snapshot_tree(&lib);
        let err4 = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib.clone(),
            lib_name: "Demo".into(),
            name: "Existing".into(),
            description: "v4".into(),
            keywords: String::new(),
            fields: vec![],
            schematic_text: sch2.into(),
            is_update: false,
            allow_overwrite: true,
            replace_damaged: false,
            expected_stamp: None,
            ..Default::default()
        })
        .unwrap_err();
        assert!(matches!(err4, WriteError::TargetExists(_)));
        assert_eq!(snapshot_tree(&lib), snap_before);

        // 5. SaveBlockFault::WriteSch on a NEW block leaves library byte-identical
        let snap_before = snapshot_tree(&lib);
        let err5 = save_schematic_design_block_with_fault(
            &SaveSchBlockRequest {
                lib_dir: lib.clone(),
                lib_name: "Demo".into(),
                name: "NewWriteSchFail".into(),
                description: String::new(),
                keywords: String::new(),
                fields: vec![],
                schematic_text: sch1.into(),
                is_update: false,
                allow_overwrite: false,
                replace_damaged: false,
                expected_stamp: None,
                ..Default::default()
            },
            Some(SaveBlockFault::WriteSch),
        )
        .unwrap_err();
        assert!(matches!(err5, WriteError::Io { .. }));
        assert_eq!(snapshot_tree(&lib), snap_before);

        // 6. SaveBlockFault::WriteSch on an EXISTING block (with damaged JSON -> backup removed)
        let dmg_dir = lib.join("DamagedBlk.kicad_block");
        fs::create_dir_all(&dmg_dir).unwrap();
        fs::write(dmg_dir.join("DamagedBlk.kicad_sch"), sch1).unwrap();
        fs::write(dmg_dir.join("DamagedBlk.json"), "{not valid json").unwrap();
        let dmg_entry = load_block_entry("Demo", "DamagedBlk", dmg_dir.clone(), false);
        let (_, dmg_stamp) = load_fresh_with_stamp(&dmg_entry).unwrap();
        let snap_before = snapshot_tree(&lib);
        let err6 = save_schematic_design_block_with_fault(
            &SaveSchBlockRequest {
                lib_dir: lib.clone(),
                lib_name: "Demo".into(),
                name: "DamagedBlk".into(),
                description: "fixed".into(),
                keywords: String::new(),
                fields: vec![],
                schematic_text: sch2.into(),
                is_update: true,
                allow_overwrite: true,
                replace_damaged: true,
                expected_stamp: Some(dmg_stamp.clone()),
                ..Default::default()
            },
            Some(SaveBlockFault::WriteSch),
        )
        .unwrap_err();
        assert!(matches!(err6, WriteError::Io { .. }));
        assert_eq!(snapshot_tree(&lib), snap_before);

        // 7. SaveBlockFault::WriteJson on an existing block with damaged JSON restores .kicad_sch AND removes .json.bak
        let err7 = save_schematic_design_block_with_fault(
            &SaveSchBlockRequest {
                lib_dir: lib.clone(),
                lib_name: "Demo".into(),
                name: "DamagedBlk".into(),
                description: "fixed".into(),
                keywords: String::new(),
                fields: vec![],
                schematic_text: sch2.into(),
                is_update: true,
                allow_overwrite: true,
                replace_damaged: true,
                expected_stamp: Some(dmg_stamp),
                ..Default::default()
            },
            Some(SaveBlockFault::WriteJson),
        )
        .unwrap_err();
        assert!(matches!(err7, WriteError::Io { .. }));
        assert_eq!(snapshot_tree(&lib), snap_before);

        // 8. SaveBlockFault::WriteJson on an existing PCB-only block (no prior .kicad_sch) removes newly written .kicad_sch
        let pcb_only_dir = lib.join("PcbOnly.kicad_block");
        fs::create_dir_all(&pcb_only_dir).unwrap();
        fs::write(pcb_only_dir.join("PcbOnly.kicad_pcb"), "(kicad_pcb)").unwrap();
        fs::write(pcb_only_dir.join("PcbOnly.json"), "{\"description\":\"\",\"keywords\":\"\",\"fields\":{}}").unwrap();
        let pcb_entry = load_block_entry("Demo", "PcbOnly", pcb_only_dir.clone(), false);
        let (_, pcb_stamp) = load_fresh_with_stamp(&pcb_entry).unwrap();
        let snap_before = snapshot_tree(&lib);
        let err8 = save_schematic_design_block_with_fault(
            &SaveSchBlockRequest {
                lib_dir: lib.clone(),
                lib_name: "Demo".into(),
                name: "PcbOnly".into(),
                description: "added sch".into(),
                keywords: String::new(),
                fields: vec![],
                schematic_text: sch1.into(),
                is_update: true,
                allow_overwrite: true,
                replace_damaged: false,
                expected_stamp: Some(pcb_stamp),
                ..Default::default()
            },
            Some(SaveBlockFault::WriteJson),
        )
        .unwrap_err();
        assert!(matches!(err8, WriteError::Io { .. }));
        assert_eq!(snapshot_tree(&lib), snap_before);

        // 9. Real unwritable library directory (Unix chmod 0555) leaves library byte-identical
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro_lib = tmp.path().join("ReadOnly.kicad_blocks");
            fs::create_dir_all(&ro_lib).unwrap();
            let snap_ro = snapshot_tree(&ro_lib);
            fs::set_permissions(&ro_lib, fs::Permissions::from_mode(0o555)).unwrap();
            let err_ro = save_schematic_design_block(&SaveSchBlockRequest {
                lib_dir: ro_lib.clone(),
                lib_name: "ReadOnly".into(),
                name: "CannotCreate".into(),
                description: String::new(),
                keywords: String::new(),
                fields: vec![],
                schematic_text: sch1.into(),
                is_update: false,
                allow_overwrite: false,
                replace_damaged: false,
                expected_stamp: None,
                ..Default::default()
            })
            .unwrap_err();
            fs::set_permissions(&ro_lib, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(matches!(err_ro, WriteError::Io { .. }));
            assert_eq!(snapshot_tree(&ro_lib), snap_ro);
        }
    }

    #[test]
    fn prepare_selection_schematic_handles_groups_sheets_and_lib_symbols() {
        let sch = r#"(kicad_sch
            (version 20261130)
            (generator "eeschema")
            (uuid "00000000-0000-4000-8000-000000000001")
            (paper "A4")
            (lib_symbols
                (symbol "Device:R_Base" (pin_numbers (hide yes)))
                (symbol "Device:R" (extends "R_Base"))
                (symbol "Device:C" (pin_numbers (hide yes)))
            )
            (wire (pts (xy 0 0) (xy 10 0)) (uuid "w-1"))
            (symbol (lib_id "Device:R") (at 10 10 0) (uuid "s-1")
                (property "Reference" "R1" (at 10 10 0))
                (property "Value" "10k" (at 10 12 0))
            )
            (symbol (lib_id "Device:C") (at 20 10 0) (uuid "s-2")
                (property "Reference" "C1" (at 20 10 0))
                (property "Value" "100n" (at 20 12 0))
            )
            (sheet (at 40 40) (size 20 10) (uuid "sh-1")
                (property "Sheetname" "Power" (at 40 39 0))
                (property "Sheetfile" "power.kicad_sch" (at 40 51 0))
                (property "Author" "Alex" (at 40 45 0))
            )
            (group "InnerG" (uuid "g-inner") (members "w-1"))
            (group "OuterG" (uuid "g-outer") (lib_id "Demo:Stage") (members "g-inner" "s-1"))
            (group "WithSheet" (uuid "g-sheet") (members "sh-1"))
            (group "DupLinked" (uuid "g-dup") (lib_id "Demo:Stage") (members "s-2"))
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no)
        )"#;

        // 1. Empty / unknown selection refused
        assert!(prepare_selection_schematic(sch, &[], None).is_err());
        assert!(prepare_selection_schematic(sch, &["nonexistent".into()], None).is_err());

        // 2. Single selected sheet delegates to SingleSheet with user fields
        let single_sh = prepare_selection_schematic(sch, &["sh-1".into()], None).unwrap();
        assert_eq!(
            single_sh,
            PreparedSelection::SingleSheet {
                sheet_uuid: "sh-1".into(),
                sheet_name: "Power".into(),
                sheet_file: "power.kicad_sch".into(),
                fields: vec![("Author".into(), "Alex".into())],
            }
        );

        // 3. Direct sheet selected alongside another item is refused (matches 17.4),
        // while a sheet inside a selected group (linked or unlinked) is allowed (C1d).
        let err_direct =
            prepare_selection_schematic(sch, &["s-1".into(), "sh-1".into()], None).unwrap_err();
        assert!(err_direct.contains("nested sheets"), "{err_direct}");
        let PreparedSelection::Items {
            schematic_text: grp_sheet_text,
            default_name: grp_sheet_name,
            outer_group_uuid: grp_sheet_og,
            ..
        } = prepare_selection_schematic(sch, &["g-sheet".into()], None).unwrap()
        else {
            panic!("expected Items for group containing sheet");
        };
        assert_eq!(grp_sheet_name.as_deref(), Some("WithSheet"));
        assert_eq!(grp_sheet_og.as_deref(), Some("g-sheet"));
        assert!(grp_sheet_text.contains("power.kicad_sch"));

        // 4. Single outer group strips outer group, keeps InnerG + w-1 + s-1, includes Device:R + Device:R_Base, omits Device:C
        let PreparedSelection::Items {
            schematic_text,
            default_name,
            outer_group_uuid,
            outer_group_has_link,
            member_uuids,
        } = prepare_selection_schematic(sch, &["g-outer".into()], None).unwrap()
        else {
            panic!("expected Items");
        };
        assert_eq!(default_name.as_deref(), Some("OuterG"));
        assert_eq!(outer_group_uuid.as_deref(), Some("g-outer"));
        assert!(outer_group_has_link);
        assert!(member_uuids.is_empty());
        assert!(!schematic_text.contains("OuterG"));
        assert!(schematic_text.contains("InnerG"));
        assert!(schematic_text.contains("w-1"));
        assert!(schematic_text.contains("s-1"));
        assert!(schematic_text.contains("Device:R_Base"));
        assert!(schematic_text.contains("Device:R"));
        assert!(!schematic_text.contains("Device:C"));

        // 5. Update from Selection with linked group + extra item extends the linked group
        let PreparedSelection::Items {
            schematic_text: upd_text,
            outer_group_uuid: upd_og,
            member_uuids: extras,
            ..
        } = prepare_selection_schematic(
            sch,
            &["g-outer".into(), "s-2".into()],
            Some("Demo:Stage"),
        )
        .unwrap()
        else {
            panic!("expected Items");
        };
        assert_eq!(upd_og.as_deref(), Some("g-outer"));
        assert_eq!(extras, vec!["s-2".to_string()]);
        assert!(upd_text.contains("Device:R"));
        assert!(upd_text.contains("Device:C"));

        // 6. Update from Selection with two groups linked to the same block is refused
        let err2 = prepare_selection_schematic(
            sch,
            &["g-outer".into(), "g-dup".into()],
            Some("Demo:Stage"),
        )
        .unwrap_err();
        assert!(err2.contains("more than one group"), "{err2}");
    }

    #[test]
    fn prepare_selection_keeps_lib_name_rule_area_a4_and_refuses_missing_items_or_defs() {
        let sch = r#"(kicad_sch
            (version 20261130)
            (generator "eeschema")
            (uuid "00000000-0000-4000-8000-000000000001")
            (paper "A3")
            (title_block (title "Source A3"))
            (lib_symbols
                (symbol "ecc83-pp:R" (pin_numbers (hide yes)))
                (symbol "R_1" (pin_numbers (hide yes)))
            )
            (symbol (lib_id "ecc83-pp:R") (lib_name "R_1") (at 20 10 0) (uuid "s-local")
                (property "Reference" "R2" (at 20 10 0))
                (property "Value" "4.7k" (at 20 12 0))
            )
            (symbol (lib_id "MissingLib:Ghost") (at 30 10 0) (uuid "s-missing-def")
                (property "Reference" "U1" (at 30 10 0))
                (property "Value" "Ghost" (at 30 12 0))
            )
            (rule_area (polyline (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 0)) (uuid "ra-1")))
            (bus_alias "BA" (members "A") (uuid "unindexed-item-uuid"))
            (group "WithRule" (uuid "g-ra") (members "s-local" "ra-1"))
            (group "WithDeadMember" (uuid "g-dead") (members "s-local" "ghost-member"))
            (group "WithUnindexedMember" (uuid "g-unidx") (members "s-local" "unindexed-item-uuid"))
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no)
        )"#;

        // 1. Symbol with lib_name keeps R_1 (not ecc83-pp:R), rule_area kept via nested polyline uuid,
        //    and paper is fresh A4 without source title_block (matches 17.4 SCH_SCREEN).
        let PreparedSelection::Items { schematic_text, .. } =
            prepare_selection_schematic(sch, &["g-ra".into()], None).unwrap()
        else {
            panic!("expected Items");
        };
        assert!(schematic_text.contains("(symbol \"R_1\""), "{schematic_text}");
        assert!(!schematic_text.contains("(symbol \"ecc83-pp:R\""), "{schematic_text}");
        assert!(schematic_text.contains("(rule_area"), "{schematic_text}");
        assert!(schematic_text.contains("ra-1"), "{schematic_text}");
        assert!(schematic_text.contains("(paper \"A4\")"), "{schematic_text}");
        assert!(!schematic_text.contains("Source A3"), "{schematic_text}");

        // 2. Missing symbol definition is refused and names the symbol.
        let err_def = prepare_selection_schematic(sch, &["s-missing-def".into()], None).unwrap_err();
        assert!(err_def.contains("MissingLib:Ghost"), "{err_def}");

        // 3. Unknown selected UUID is still refused (never dropped silently).
        let err_sel =
            prepare_selection_schematic(sch, &["s-local".into(), "deleted-uuid".into()], None)
                .unwrap_err();
        assert!(err_sel.contains("deleted-uuid"), "{err_sel}");

        // 4. Dead group member (absent everywhere in the sheet) is ignored so old files remain saveable.
        let PreparedSelection::Items {
            schematic_text: dead_sch,
            default_name: dead_name,
            ..
        } = prepare_selection_schematic(sch, &["g-dead".into()], None).unwrap()
        else {
            panic!("expected Items");
        };
        assert_eq!(dead_name.as_deref(), Some("WithDeadMember"));
        assert!(dead_sch.contains("s-local"));
        assert!(!dead_sch.contains("ghost-member"));

        // 5. Group member whose UUID DOES appear in the sheet text (unindexed item) is STILL refused.
        let err_unidx = prepare_selection_schematic(sch, &["g-unidx".into()], None).unwrap_err();
        assert!(err_unidx.contains("unindexed-item-uuid"), "{err_unidx}");
    }

    fn snapshot_dir_bytes(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        fn walk(root: &Path, cur: &Path, out: &mut std::collections::BTreeMap<PathBuf, Vec<u8>>) {
            let Ok(rd) = fs::read_dir(cur) else { return };
            for entry in rd.flatten() {
                let p = entry.path();
                let rel = p.strip_prefix(root).unwrap().to_path_buf();
                if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    walk(root, &p, out);
                } else if let Ok(bytes) = fs::read(&p) {
                    out.insert(rel, bytes);
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        walk(dir, dir, &mut out);
        out
    }

    const SAMPLE_PCB_1: &str = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (layers (0 "F.Cu" signal)) (segment (start 0 0) (end 10 0) (width 0.25) (layer "F.Cu") (net "VIN") (uuid "11111111-0000-4000-8000-000000000001")))"#;
    const SAMPLE_PCB_2: &str = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (layers (0 "F.Cu" signal)) (segment (start 0 0) (end 20 0) (width 0.3) (layer "F.Cu") (net "GND") (uuid "11111111-0000-4000-8000-000000000002")))"#;

    #[test]
    fn save_board_design_block_fault_injection_rollback_stamps_readonly_and_preservation() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("BoardLib.kicad_blocks");
        fs::create_dir_all(&lib).unwrap();

        // 1. New block fault injection at every step: library stays byte-identical and empty.
        let empty_snap = snapshot_dir_bytes(&lib);
        for fault in [
            SaveBoardFault::WritePcbTemp,
            SaveBoardFault::WriteJsonTemp,
            SaveBoardFault::RenameNewDir,
        ] {
            let req = SaveBoardBlockRequest {
                lib_name: "BoardLib".into(),
                lib_dir: lib.clone(),
                name: "FreshBlock".into(),
                board_text: SAMPLE_PCB_1.into(),
                description: "fresh".into(),
                keywords: "pcb".into(),
                fields: vec![("Rev".into(), "A".into())],
                is_update: false,
                allow_overwrite: false,
                expected_stamp: None,
                replace_damaged: false,
            };
            assert!(save_board_design_block_with_fault(&req, Some(fault)).is_err());
            assert_eq!(snapshot_dir_bytes(&lib), empty_snap, "fault={fault:?}");
            assert_eq!(fs::read_dir(&lib).unwrap().count(), 0, "no staging dir left for {fault:?}");
        }

        // Crash leftover `.staging` directory is NEVER listed as a design block.
        let leftover = lib.join(".bp-tmp-Crash-999-1.staging");
        fs::create_dir(&leftover).unwrap();
        fs::write(leftover.join("Crash.kicad_pcb"), SAMPLE_PCB_1).unwrap();
        let scanned = crate::editors::design_block_io::load_library_dir(
            "BoardLib",
            &lib.display().to_string(),
            "",
            Some(lib.clone()),
        );
        assert!(scanned.blocks.is_empty(), "staging leftovers must not be listed");
        fs::remove_dir_all(&leftover).unwrap();

        // 2. Successful new block creation via staging rename.
        let new_req = SaveBoardBlockRequest {
            lib_name: "BoardLib".into(),
            lib_dir: lib.clone(),
            name: "PowerStage".into(),
            board_text: SAMPLE_PCB_1.into(),
            description: "initial".into(),
            keywords: "power".into(),
            fields: vec![("Rev".into(), "1".into())],
            is_update: false,
            allow_overwrite: false,
            expected_stamp: None,
            replace_damaged: false,
        };
        let created = save_board_design_block(&new_req).unwrap();
        assert_eq!(created.final_name, "PowerStage");
        assert!(created.pcb_path.is_file() && created.json_path.is_file());

        // Add sibling .kicad_sch, unknown JSON key, and extra file to verify preservation.
        let sch_path = created.final_dir.join("PowerStage.kicad_sch");
        let extra_path = created.final_dir.join("README.md");
        fs::write(&sch_path, "(kicad_sch (version 20260306))\n").unwrap();
        fs::write(&extra_path, "keep me\n").unwrap();
        fs::write(
            &created.json_path,
            "{\n\"description\": \"initial\",\n\"keywords\": \"power\",\n\"fields\": {\"Rev\": \"1\"},\n\"custom_tool\": {\"v\": 42}\n}\n",
        )
        .unwrap();

        let entry = load_block_entry("BoardLib", "PowerStage", created.final_dir.clone(), false);
        let (_, stamp) = load_fresh_with_stamp(&entry).unwrap();
        let before_ow = snapshot_dir_bytes(&lib);

        // 3. Agents/API no-overwrite guard: allow_overwrite=false is refused on Save and Update.
        let no_ow_save = SaveBoardBlockRequest {
            allow_overwrite: false,
            expected_stamp: Some(stamp.clone()),
            ..new_req.clone()
        };
        assert!(matches!(save_board_design_block(&no_ow_save), Err(WriteError::TargetExists(_))));
        let no_ow_upd = SaveBoardBlockRequest {
            is_update: true,
            allow_overwrite: false,
            expected_stamp: Some(stamp.clone()),
            ..new_req.clone()
        };
        assert!(matches!(save_board_design_block(&no_ow_upd), Err(WriteError::TargetExists(_))));

        // 4. Overwrite Save fault injection at every step: library stays byte-identical.
        let ow_req = SaveBoardBlockRequest {
            board_text: SAMPLE_PCB_2.into(),
            description: "updated".into(),
            allow_overwrite: true,
            expected_stamp: Some(stamp.clone()),
            ..new_req.clone()
        };
        for fault in [
            SaveBoardFault::WritePcbTemp,
            SaveBoardFault::WriteJsonTemp,
            SaveBoardFault::RenamePcb,
            SaveBoardFault::RenameJson,
        ] {
            assert!(save_board_design_block_with_fault(&ow_req, Some(fault)).is_err());
            assert_eq!(snapshot_dir_bytes(&lib), before_ow, "overwrite fault={fault:?}");
        }

        // 5. Catastrophic double failure: error message names the kept `.bp-old.` backup file path.
        let cat_err =
            save_board_design_block_with_fault(&ow_req, Some(SaveBoardFault::RestorePcbAfterJsonFail))
                .unwrap_err();
        let cat_msg = cat_err.message();
        assert!(cat_msg.contains(".bp-old."), "must name kept backup file: {cat_msg}");
        // Clean up the intentionally stranded backup and restore original pcb for next checks.
        for e in fs::read_dir(&created.final_dir).unwrap().flatten() {
            if e.file_name().to_string_lossy().contains(".bp-old.") {
                fs::rename(e.path(), &created.pcb_path).unwrap();
            }
        }
        assert_eq!(snapshot_dir_bytes(&lib), before_ow);

        // 6. Stale stamp on Update (even when an extra file README.md changed!) -> ExternalConflict.
        let (_, stamp2) = load_fresh_with_stamp(&entry).unwrap();
        fs::write(&extra_path, "changed externally!\n").unwrap();
        let stale_upd = SaveBoardBlockRequest {
            board_text: SAMPLE_PCB_2.into(),
            is_update: true,
            allow_overwrite: true,
            expected_stamp: Some(stamp2),
            ..new_req.clone()
        };
        assert!(matches!(
            save_board_design_block(&stale_upd),
            Err(WriteError::ExternalConflict(_))
        ));

        // 7. Update writes `.kicad_pcb` ONLY; `.json` (with unknown key), `.kicad_sch`, and extra stay byte-identical.
        let (_, stamp3) = load_fresh_with_stamp(&entry).unwrap();
        let json_before = fs::read(&created.json_path).unwrap();
        let sch_before = fs::read(&sch_path).unwrap();
        let upd_req = SaveBoardBlockRequest {
            board_text: SAMPLE_PCB_2.into(),
            description: "SHOULD_NOT_BE_WRITTEN".into(),
            is_update: true,
            allow_overwrite: true,
            expected_stamp: Some(stamp3.clone()),
            ..new_req.clone()
        };
        // Update fault injection leaves library byte-identical.
        let before_upd = snapshot_dir_bytes(&lib);
        for fault in [SaveBoardFault::WritePcbTemp, SaveBoardFault::RenamePcb] {
            assert!(save_board_design_block_with_fault(&upd_req, Some(fault)).is_err());
            assert_eq!(snapshot_dir_bytes(&lib), before_upd, "update fault={fault:?}");
        }
        save_board_design_block(&upd_req).unwrap();
        assert_eq!(fs::read_to_string(&created.pcb_path).unwrap(), SAMPLE_PCB_2);
        assert_eq!(fs::read(&created.json_path).unwrap(), json_before);
        assert_eq!(fs::read(&sch_path).unwrap(), sch_before);

        // 8. Save overwrite preserves `.kicad_sch` and unknown JSON keys while updating description.
        let (_, stamp4) = load_fresh_with_stamp(&entry).unwrap();
        let save_ow_ok = SaveBoardBlockRequest {
            board_text: SAMPLE_PCB_1.into(),
            description: "new desc".into(),
            is_update: false,
            allow_overwrite: true,
            expected_stamp: Some(stamp4),
            ..new_req.clone()
        };
        save_board_design_block(&save_ow_ok).unwrap();
        assert_eq!(fs::read(&sch_path).unwrap(), sch_before);
        let new_json = fs::read_to_string(&created.json_path).unwrap();
        assert!(new_json.contains("\"new desc\"") && new_json.contains("\"custom_tool\""), "{new_json}");

        // 9. Deleted block while Update dialog is open -> ExternalConflict, NOT recreated!
        let (_, stamp5) = load_fresh_with_stamp(&entry).unwrap();
        fs::remove_dir_all(&created.final_dir).unwrap();
        let del_upd = SaveBoardBlockRequest {
            is_update: true,
            allow_overwrite: true,
            expected_stamp: Some(stamp5),
            ..new_req.clone()
        };
        assert!(matches!(
            save_board_design_block(&del_upd),
            Err(WriteError::ExternalConflict(_))
        ));
        assert!(!created.final_dir.exists(), "deleted block must not be recreated");

        // 10. Read-only library refuses creation and leaves library byte-identical (Unix).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let ro_lib = tmp.path().join("ReadOnly.kicad_blocks");
            fs::create_dir_all(&ro_lib).unwrap();
            let ro_before = snapshot_dir_bytes(&ro_lib);
            fs::set_permissions(&ro_lib, fs::Permissions::from_mode(0o555)).unwrap();
            let ro_req = SaveBoardBlockRequest {
                lib_dir: ro_lib.clone(),
                ..new_req.clone()
            };
            let res = save_board_design_block(&ro_req);
            fs::set_permissions(&ro_lib, fs::Permissions::from_mode(0o755)).unwrap();
            assert!(res.is_err());
            assert_eq!(snapshot_dir_bytes(&ro_lib), ro_before);
        }
    }

    #[test]
    fn prepare_selection_board_covers_nested_shell_handpicked_generator_extras_and_warnings() {
        let pcb = r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
            (general (thickness 1.6))
            (paper "A3")
            (title_block (title "Secret Board"))
            (layers (0 "F.Cu" signal "TopSig") (2 "B.Cu" signal))
            (setup (pad_to_mask_clearance 0.05) (stackup (layer "F.Cu" (type "copper") (thickness 0.035))))
            (embedded_files (file (name "m.step") (type model) (data "AA==")))
            (footprint "L:R" (layer "F.Cu") (at 10 10) (uuid "fp-1")
                (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu") (net "VIN") (uuid "p-1"))
                (model "kicad-embed://m.step"))
            (segment (start 10 10) (end 20 10) (width 0.25) (layer "F.Cu") (net "VIN") (uuid "seg-1"))
            (segment (start 20 10) (end 30 10) (width 0.25) (layer "F.Cu") (net "GND") (uuid "seg-2"))
            (segment (start 30 10) (end 40 10) (width 0.25) (layer "F.Cu") (net "OUT") (uuid "seg-3"))
            (group "Inner" (uuid "g-inner") (members "fp-1" "seg-1"))
            (group "Shell" (uuid "g-shell") (members "g-inner"))
            (group "Outer" (uuid "g-outer") (lib_id "TestLib:Power") (members "g-shell" "seg-2"))
            (generated (uuid "gen-1") (type "tuning_pattern") (name "Meander") (members "seg-3")))"#;

        // 1. Nested groups: selecting all 3 leaves matches outermost `Outer`, strips `Outer`,
        //    keeps `Shell` and `Inner`, omits paper/title_block/embedded_files, keeps layers/setup,
        //    and warns about `kicad-embed://`.
        let p_outer = prepare_selection_board(
            pcb,
            &["fp-1".into(), "seg-1".into(), "seg-2".into()],
            None,
            None,
            false,
            &[],
        )
        .unwrap();
        assert_eq!(p_outer.outer_group_uuid.as_deref(), Some("g-outer"));
        assert_eq!(p_outer.default_name.as_deref(), Some("Outer"));
        assert!(p_outer.outer_group_has_link);
        assert!(!p_outer.board_text.contains("g-outer"));
        assert!(p_outer.board_text.contains("g-shell") && p_outer.board_text.contains("g-inner"));
        assert!(p_outer.board_text.contains("\"TopSig\"") && p_outer.board_text.contains("(stackup"));
        assert!(!p_outer.board_text.contains("(paper ") && !p_outer.board_text.contains("(title_block") && !p_outer.board_text.contains("(embedded_files"));
        assert!(p_outer.warnings.iter().any(|w| w.contains("embedded files")));

        // 2. Group whose ONLY member is a group (`Shell { Inner { fp-1, seg-1 } }`):
        //    hand-picking {fp-1, seg-1} matches `Shell` (outermost!), strips `Shell`, keeps `Inner`.
        let p_shell = prepare_selection_board(
            pcb,
            &["fp-1".into(), "seg-1".into()],
            None,
            None,
            false,
            &[],
        )
        .unwrap();
        assert_eq!(p_shell.outer_group_uuid.as_deref(), Some("g-shell"));
        assert!(!p_shell.board_text.contains("g-shell"));
        assert!(p_shell.board_text.contains("g-inner"));

        // 3. Entered inside `Shell`: `Shell` and ancestor `Outer` are forbidden, so {fp-1, seg-1} matches `Inner`.
        let p_entered = prepare_selection_board(
            pcb,
            &["fp-1".into(), "seg-1".into()],
            Some("g-shell"),
            None,
            false,
            &[],
        )
        .unwrap();
        assert_eq!(p_entered.outer_group_uuid.as_deref(), Some("g-inner"));
        assert!(!p_entered.board_text.contains("g-inner"));

        // 4. Single selected `PCB_GENERATOR`: Save (`allow_generator=false`) keeps it and wraps in new outer group;
        //    Update (`allow_generator=true`) strips it.
        let p_gen_save =
            prepare_selection_board(pcb, &["seg-3".into()], None, None, false, &[]).unwrap();
        assert_eq!(p_gen_save.outer_group_uuid, None);
        assert_eq!(p_gen_save.member_uuids, vec!["gen-1"]);
        assert!(p_gen_save.board_text.contains("gen-1"));

        let p_gen_upd = prepare_selection_board(
            pcb,
            &["seg-3".into()],
            None,
            Some("TestLib:Power"),
            true,
            &[],
        )
        .unwrap();
        assert_eq!(p_gen_upd.outer_group_uuid.as_deref(), Some("gen-1"));
        assert!(p_gen_upd.outer_is_generator);
        assert!(!p_gen_upd.board_text.contains("gen-1"));

        // 5. Linked group + extra item on Update: matches `Outer` + extra `gen-1`.
        let p_ext = prepare_selection_board(
            pcb,
            &["fp-1".into(), "seg-1".into(), "seg-2".into(), "seg-3".into()],
            None,
            Some("TestLib:Power"),
            true,
            &[],
        )
        .unwrap();
        assert_eq!(p_ext.outer_group_uuid.as_deref(), Some("g-outer"));
        assert_eq!(p_ext.member_uuids, vec!["gen-1"]);

        // 6. Footprint children only -> refused; mixed -> warns naming what was left out.
        let err_children =
            prepare_selection_board(pcb, &[], None, None, false, &["footprint pad".into()])
                .unwrap_err();
        assert!(err_children.contains("footprint pad"), "{err_children}");

        let p_mixed = prepare_selection_board(
            pcb,
            &["seg-2".into()],
            None,
            None,
            false,
            &["footprint text".into()],
        )
        .unwrap();
        assert!(p_mixed.warnings.iter().any(|w| w.contains("footprint text")));
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn real_engine_board_design_block_group_moves_items_out_of_old_group_and_removes_empty_old_group() {
        let dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("db4b_groups.kicad_pcb");
        std::fs::write(
            &pcb,
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
              (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
              (setup (pad_to_mask_clearance 0))
              (segment (start 0 0) (end 10 0) (width 0.25) (layer "F.Cu") (net "N1") (uuid "11111111-0000-4000-8000-000000000001"))
              (segment (start 0 5) (end 10 5) (width 0.25) (layer "F.Cu") (net "N1") (uuid "11111111-0000-4000-8000-000000000002"))
              (segment (start 0 10) (end 10 10) (width 0.25) (layer "F.Cu") (net "N2") (uuid "11111111-0000-4000-8000-000000000003"))
              (group "OldGroup" (uuid "11111111-0000-4000-8000-000000000090")
                (members "11111111-0000-4000-8000-000000000001" "11111111-0000-4000-8000-000000000002")))"#,
        )
        .unwrap();
        let mut doc = crate::engine::Document::open(&pcb).unwrap();
        let before = doc.text().unwrap();

        // Case A: take 1 of 2 members from OldGroup -> OldGroup shrinks to the remaining member; 1 undo restores exact bytes.
        doc.group_op(crate::engine::GroupOp::DesignBlockCreate {
            name: "BlockA".into(),
            lib_id: "Lib:BlockA".into(),
            member_uuids: vec![
                "11111111-0000-4000-8000-000000000001".into(),
                "11111111-0000-4000-8000-000000000003".into(),
            ],
        })
        .unwrap();
        let parsed_a = super::super::sexpr::parse(&doc.text().unwrap()).unwrap();
        let old_a = parsed_a
            .all("group")
            .find(|g| g.arg(0) == "OldGroup")
            .expect("OldGroup keeps remaining member");
        assert_eq!(old_a.get("members").unwrap().items().len(), 2); // ["members", seg2]
        let new_a = parsed_a
            .all("group")
            .find(|g| g.arg(0) == "BlockA")
            .expect("BlockA created");
        assert_eq!(new_a.get("lib_id").unwrap().arg(0), "Lib:BlockA");
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);

        // Case B: take ALL members from OldGroup -> OldGroup becomes empty and is removed; 1 undo restores exact bytes.
        doc.group_op(crate::engine::GroupOp::DesignBlockCreate {
            name: "BlockB".into(),
            lib_id: "Lib:BlockB".into(),
            member_uuids: vec![
                "11111111-0000-4000-8000-000000000001".into(),
                "11111111-0000-4000-8000-000000000002".into(),
                "11111111-0000-4000-8000-000000000003".into(),
            ],
        })
        .unwrap();
        let parsed_b = super::super::sexpr::parse(&doc.text().unwrap()).unwrap();
        assert!(
            parsed_b.all("group").all(|g| g.arg(0) != "OldGroup"),
            "empty OldGroup must be removed"
        );
        assert!(parsed_b.all("group").any(|g| g.arg(0) == "BlockB"));
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
    }

    #[test]
    fn find_single_selected_linked_group_handles_nested_entered_unlinked_dead_and_multiple() {
        // PCB with nested linked groups: Outer (Lib:Outer) contains R1, seg1, and Inner (Lib:Inner) {R2, seg2} + dead uuid;
        // plus sibling linked group Other (Lib:Other) {R3} and unlinked group Plain {R4}, and loose R5.
        let pcb = r#"(kicad_pcb (version 20260206) (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (footprint "R:R" (layer "F.Cu") (uuid "u-r1") (at 0 0))
  (segment (start 0 0) (end 1 0) (width 0.25) (layer "F.Cu") (net "GND") (uuid "u-s1"))
  (footprint "R:R" (layer "F.Cu") (uuid "u-r2") (at 5 0))
  (segment (start 5 0) (end 6 0) (width 0.25) (layer "F.Cu") (net "GND") (uuid "u-s2"))
  (footprint "R:R" (layer "F.Cu") (uuid "u-r3") (at 10 0))
  (footprint "R:R" (layer "F.Cu") (uuid "u-r4") (at 15 0))
  (footprint "R:R" (layer "F.Cu") (uuid "u-r5") (at 20 0))
  (group "Inner" (uuid "g-inner") (lib_id "Lib:Inner") (members "u-r2" "u-s2" "u-dead"))
  (group "Outer" (uuid "g-outer") (lib_id "Lib:Outer") (members "u-r1" "u-s1" "g-inner"))
  (group "Other" (uuid "g-other") (lib_id "Lib:Other") (members "u-r3"))
  (group "Plain" (uuid "g-plain") (members "u-r4"))
)"#;
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();

        // 1. Selecting all leaves of Outer (including Inner's leaves; dead member ignored) -> Outer.
        assert_eq!(
            find_single_selected_linked_group(pcb, &v(&["u-r1", "u-s1", "u-r2", "u-s2"]), None),
            Ok(SelectedLinkedGroup {
                uuid: "g-outer".into(),
                name: "Outer".into(),
                lib_id: "Lib:Outer".into(),
            })
        );
        // 2. Selecting Outer by its group UUID directly -> Outer.
        assert_eq!(
            find_single_selected_linked_group(pcb, &v(&["g-outer"]), None).unwrap().lib_id,
            "Lib:Outer"
        );
        // 3. Entering Outer and selecting Inner's leaves -> Inner (Outer is forbidden).
        assert_eq!(
            find_single_selected_linked_group(pcb, &v(&["u-r2", "u-s2"]), Some("g-outer")),
            Ok(SelectedLinkedGroup {
                uuid: "g-inner".into(),
                name: "Inner".into(),
                lib_id: "Lib:Inner".into(),
            })
        );
        // 4. Entering Outer and selecting ALL of Outer's leaves (Inner + loose u-r1/u-s1 inside Outer) -> refused!
        assert!(
            find_single_selected_linked_group(
                pcb,
                &v(&["u-r1", "u-s1", "u-r2", "u-s2"]),
                Some("g-outer")
            )
            .is_err()
        );
        // 5. Two linked groups selected (Outer + Other) -> refused!
        assert!(
            find_single_selected_linked_group(pcb, &v(&["g-outer", "g-other"]), None).is_err()
        );
        // 6. One linked group + one loose item -> refused!
        assert!(
            find_single_selected_linked_group(pcb, &v(&["g-other", "u-r5"]), None).is_err()
        );
        // 7. Unlinked group selected -> explicit unlinked refusal!
        let err = find_single_selected_linked_group(pcb, &v(&["u-r4"]), None).unwrap_err();
        assert!(err.contains("not linked"), "got: {err}");
        // 8. Schematic format works identically.
        let sch = r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "sch-root")
  (symbol (lib_id "Device:R") (at 10 10 0) (uuid "s-r1"))
  (wire (pts (xy 10 10) (xy 20 10)) (uuid "s-w1"))
  (group "SchBlk" (uuid "g-sch") (lib_id "SchLib:Amp") (members "s-r1" "s-w1"))
)"#;
        assert_eq!(
            find_single_selected_linked_group(sch, &v(&["s-r1", "s-w1"]), None),
            Ok(SelectedLinkedGroup {
                uuid: "g-sch".into(),
                name: "SchBlk".into(),
                lib_id: "SchLib:Amp".into(),
            })
        );

        // 9. parse_design_block_lib_id & find_entry_by_lib_id.
        assert_eq!(parse_design_block_lib_id("Lib:Blk"), Some(("Lib", "Blk")));
        assert_eq!(parse_design_block_lib_id("NoColon"), None);
        assert_eq!(parse_design_block_lib_id(":EmptyLib"), None);
        assert_eq!(parse_design_block_lib_id("EmptyBlk:"), None);
    }

    #[test]
    fn find_single_selected_linked_group_handles_nested_tuning_pattern_and_empty_group() {
        let pcb = r#"(kicad_pcb (version 20260206) (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (footprint "R:R" (layer "F.Cu") (uuid "u-r1") (at 0 0))
  (segment (start 0 0) (end 1 0) (width 0.25) (layer "F.Cu") (net "GND") (uuid "u-t1"))
  (segment (start 1 0) (end 2 0) (width 0.25) (layer "F.Cu") (net "GND") (uuid "u-t2"))
  (generated (uuid "gen-tune") (type tuning_pattern) (name "Tune1") (layer "F.Cu") (members "u-t1" "u-t2"))
  (group "EmptyInner" (uuid "g-empty") (members))
  (group "WithTune" (uuid "g-tune") (lib_id "Lib:WithTune") (members "u-r1" "gen-tune"))
  (group "WithEmpty" (uuid "g-withemp") (lib_id "Lib:WithEmpty") (members "u-r1" "g-empty"))
)"#;
        let v = |xs: &[&str]| xs.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();

        // 1. Linked group holding a tuning pattern, selected by its leaves -> resolves to WithTune.
        assert_eq!(
            find_single_selected_linked_group(pcb, &v(&["u-r1", "u-t1", "u-t2"]), None),
            Ok(SelectedLinkedGroup {
                uuid: "g-tune".into(),
                name: "WithTune".into(),
                lib_id: "Lib:WithTune".into(),
            })
        );
        // 2. Selecting only the tuning pattern's leaves -> generator itself is unlinked (refused).
        let gen_err = find_single_selected_linked_group(pcb, &v(&["u-t1", "u-t2"]), None).unwrap_err();
        assert!(gen_err.contains("not linked"), "got: {gen_err}");

        // 3. Linked group holding a nested empty group -> resolves to WithEmpty.
        let pcb_empty = r#"(kicad_pcb (version 20260206) (generator "pcbnew")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
  (footprint "R:R" (layer "F.Cu") (uuid "u-r1") (at 0 0))
  (group "EmptyInner" (uuid "g-empty") (members))
  (group "WithEmpty" (uuid "g-withemp") (lib_id "Lib:WithEmpty") (members "u-r1" "g-empty"))
)"#;
        assert_eq!(
            find_single_selected_linked_group(pcb_empty, &v(&["u-r1"]), None),
            Ok(SelectedLinkedGroup {
                uuid: "g-withemp".into(),
                name: "WithEmpty".into(),
                lib_id: "Lib:WithEmpty".into(),
            })
        );
    }

    #[test]
    fn find_entry_by_lib_id_is_exact_and_refuses_case_only_match() {
        let dir = tempfile::tempdir().unwrap();
        let lib_dir = dir.path().join("TestLib.kicad_blocks");
        std::fs::create_dir_all(&lib_dir).unwrap();
        mk_block(&lib_dir, "ampblk", Some("(kicad_sch)"), Some("(kicad_pcb)"), None);
        let cat = super::super::design_block_io::DesignBlockCatalog {
            libraries: vec![super::super::design_block_io::load_library_dir(
                "TestLib",
                lib_dir.to_string_lossy().as_ref(),
                "",
                Some(lib_dir.clone()),
            )],
        };
        assert!(find_entry_by_lib_id(&cat, "TestLib:ampblk").is_some());
        assert!(
            find_entry_by_lib_id(&cat, "TestLib:AmpBlk").is_none(),
            "case-only mismatch must return None (never offer to overwrite another block)"
        );
    }

    #[test]
    fn c1d_save_subsheets_rewrites_plain_keeps_var_abs_missing_and_verifies_roundtrip() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path();
        fs::write(
            proj.join("demo.kicad_pro"),
            r#"{"meta":{"filename":"demo.kicad_pro","version":1},"text_variables":{"BLOCKS":"blocks"}}"#,
        )
        .unwrap();
        fs::create_dir_all(proj.join("blocks")).unwrap();
        let lib_dir = proj.join("TestLib.kicad_blocks");
        let inblk_dir = lib_dir.join("InBlk.kicad_block");
        fs::create_dir_all(&inblk_dir).unwrap();

        let mk_leaf = |uuid: &str, ref_s: &str, val_s: &str, nested: Option<(&str, &str)>| {
            let sh = nested
                .map(|(n, f)| {
                    format!(
                        r#"(sheet (at 120 90) (size 15 12) (uuid "{uuid}-sh")
                            (property "Sheetname" "{n}" (at 120 89 0))
                            (property "Sheetfile" "{f}" (at 120 103 0)))"#
                    )
                })
                .unwrap_or_default();
            format!(
                r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "{uuid}") (paper "A4")
                    (lib_symbols (symbol "Device:R" (symbol "R_0_1")))
                    (symbol (lib_id "Device:R") (at 100 100 0) (unit 1) (uuid "{uuid}-r")
                        (property "Reference" "{ref_s}" (at 102 99 0))
                        (property "Value" "{val_s}" (at 102 101 0)))
                    {sh}
                    (sheet_instances (path "/" (page "1")))
                    (embedded_fonts no))"#
            )
        };

        // Child files: in-block, project-root (with nested grandchild), variable, absolute.
        let inblk_sub = inblk_dir.join("sub.kicad_sch");
        let proj_grand = proj.join("grandchild.kicad_sch");
        let proj_child = proj.join("child.kicad_sch");
        let var_sub = proj.join("blocks/var_sub.kicad_sch");
        let abs_sub = proj.join("abs_sub.kicad_sch");
        fs::write(&inblk_sub, mk_leaf("1111", "R10", "10k", None)).unwrap();
        fs::write(&proj_grand, mk_leaf("2222", "R20", "100k", None)).unwrap();
        fs::write(
            &proj_child,
            mk_leaf("3333", "R30", "22k", Some(("Grand", "grandchild.kicad_sch"))),
        )
        .unwrap();
        fs::write(&var_sub, mk_leaf("4444", "R40", "4.7k", None)).unwrap();
        fs::write(&abs_sub, mk_leaf("5555", "R50", "33k", None)).unwrap();

        let snap_file = |p: &Path| (fs::read(p).unwrap(), fs::metadata(p).unwrap().modified().unwrap());
        let before_children = vec![
            (&inblk_sub, snap_file(&inblk_sub)),
            (&proj_grand, snap_file(&proj_grand)),
            (&proj_child, snap_file(&proj_child)),
            (&var_sub, snap_file(&var_sub)),
            (&abs_sub, snap_file(&abs_sub)),
        ];

        // Initial InBlk schematic referencing sub.kicad_sch inside its own folder.
        let init_blk_sch = format!(
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "aaaa") (paper "A4")
                (lib_symbols (symbol "Device:R" (symbol "R_0_1")))
                (symbol (lib_id "Device:R") (at 100 100 0) (unit 1) (uuid "aaaa-r1")
                    (property "Reference" "R1" (at 102 99 0))
                    (property "Value" "1k" (at 102 101 0)))
                (sheet (at 114 91) (size 15 12) (uuid "aaaa-sh1")
                    (property "Sheetname" "Child" (at 114 90 0))
                    (property "Sheetfile" "sub.kicad_sch" (at 114 104 0)))
                (sheet_instances (path "/" (page "1")))
                (embedded_fonts no))"#
        );
        let inblk_sch_path = inblk_dir.join("InBlk.kicad_sch");
        fs::write(&inblk_sch_path, &init_blk_sch).unwrap();
        fs::write(
            inblk_dir.join("InBlk.json"),
            r#"{"description":"old","keywords":"","fields":{}}"#,
        )
        .unwrap();

        let dest_sch = proj.join("demo.kicad_sch");
        fs::write(
            &dest_sch,
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "0000") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        )
        .unwrap();

        // 1. Place InBlk -> clip rewrites "sub.kicad_sch" relative to project ("TestLib.kicad_blocks/InBlk.kicad_block/sub.kicad_sch").
        let place_opts = crate::engine::DesignBlockPlaceOptions {
            lib_id: "TestLib:InBlk".into(),
            block_name: "InBlk".into(),
            place_as_group: true,
            keep_annotations: false,
            auto_annotate: false,
            existing_groups: HashSet::new(),
        };
        let placed1 = crate::engine::imported_design_block(
            &init_blk_sch,
            &inblk_sch_path,
            &dest_sch,
            20260306,
            &place_opts,
        )
        .unwrap();
        assert!(
            placed1
                .clip
                .contains("TestLib.kicad_blocks/InBlk.kicad_block/sub.kicad_sch"),
            "placed clip should reference block-local child relative to project: {}",
            placed1.clip
        );

        // 2. Simulate editing R1 to 47k on demo.kicad_sch (also with a shared child outside the group),
        // then prepare_selection_schematic + rewrite_block_subsheet_paths + save_schematic_design_block!
        let abs_str = abs_sub.to_string_lossy().replace('\\', "/");
        let edited_demo = format!(
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "0000") (paper "A4")
                (lib_symbols (symbol "Device:R" (symbol "R_0_1")))
                (symbol (lib_id "Device:R") (at 100 100 0) (unit 1) (uuid "d-r1")
                    (property "Reference" "R1" (at 102 99 0))
                    (property "Value" "47k" (at 102 101 0)))
                (sheet (at 114 91) (size 15 12) (uuid "d-sh-inblk")
                    (property "Sheetname" "InBlkChild" (at 114 90 0))
                    (property "Sheetfile" "TestLib.kicad_blocks/InBlk.kicad_block/sub.kicad_sch" (at 114 104 0)))
                (sheet (at 135 91) (size 15 12) (uuid "d-sh-proj")
                    (property "Sheetname" "ProjChild" (at 135 90 0))
                    (property "Sheetfile" "child.kicad_sch" (at 135 104 0)))
                (sheet (at 155 91) (size 15 12) (uuid "d-sh-var")
                    (property "Sheetname" "VarChild" (at 155 90 0))
                    (property "Sheetfile" "${{BLOCKS}}/var_sub.kicad_sch" (at 155 104 0)))
                (sheet (at 175 91) (size 15 12) (uuid "d-sh-abs")
                    (property "Sheetname" "AbsChild" (at 175 90 0))
                    (property "Sheetfile" "{abs_str}" (at 175 104 0)))
                (sheet (at 195 91) (size 15 12) (uuid "d-sh-shared-outside")
                    (property "Sheetname" "SharedOutside" (at 195 90 0))
                    (property "Sheetfile" "child.kicad_sch" (at 195 104 0)))
                (group "InBlk" (uuid "d-grp") (lib_id "TestLib:InBlk")
                    (members "d-r1" "d-sh-inblk" "d-sh-proj" "d-sh-var" "d-sh-abs"))
                (sheet_instances (path "/" (page "1")))
                (embedded_fonts no))"#
        );

        let PreparedSelection::Items { schematic_text, .. } =
            prepare_selection_schematic(&edited_demo, &["d-grp".into()], Some("TestLib:InBlk"))
                .unwrap()
        else {
            panic!("expected Items");
        };
        let ancestors = vec![dest_sch.clone()];
        let open_texts = std::collections::HashMap::new();
        let plan = rewrite_block_subsheet_paths(
            &schematic_text,
            &dest_sch,
            &ancestors,
            &open_texts,
            &inblk_dir,
        )
        .unwrap();
        assert!(plan.missing_files.is_empty(), "{:?}", plan.missing_files);
        assert_eq!(plan.direct_sheet_count, 4);
        // Rule 1: plain relative paths rewritten relative to block folder
        assert!(plan.schematic_text.contains(r#"(property "Sheetfile" "sub.kicad_sch""#));
        assert!(plan.schematic_text.contains(r#"(property "Sheetfile" "../../child.kicad_sch""#));
        // Rule 2: variable and absolute kept verbatim
        assert!(plan.schematic_text.contains(r#"(property "Sheetfile" "${BLOCKS}/var_sub.kicad_sch""#));
        assert!(plan.schematic_text.contains(&format!(r#"(property "Sheetfile" "{abs_str}""#)));
        // Rule 4: status note names external project children
        let note = subsheet_save_status_note(plan.direct_sheet_count, &plan.external_children).unwrap();
        assert!(note.contains("child.kicad_sch") && note.contains("not copied"), "{note}");

        // Rule 6: mismatched verification target refuses BEFORE touching disk
        let old_sch_bytes = fs::read(&inblk_sch_path).unwrap();
        let err_verify = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib_dir.clone(),
            lib_name: "TestLib".into(),
            name: "InBlk".into(),
            schematic_text: plan.schematic_text.clone(),
            is_update: true,
            allow_overwrite: true,
            allow_nested_sheets: true,
            expected_subsheet_targets: vec![("sub.kicad_sch".into(), proj.join("wrong.kicad_sch"))],
            ancestor_files: ancestors.clone(),
            ..Default::default()
        })
        .unwrap_err();
        assert!(err_verify.message().contains("Verification failed"), "{}", err_verify.message());
        assert_eq!(fs::read(&inblk_sch_path).unwrap(), old_sch_bytes);

        // Failed JSON write rolls back to the exact old block bytes
        let (_, stamp) = load_fresh_with_stamp(&load_block_entry(
            "TestLib",
            "InBlk",
            inblk_dir.clone(),
            false,
        ))
        .unwrap();
        let err_fault = save_schematic_design_block_with_fault(
            &SaveSchBlockRequest {
                lib_dir: lib_dir.clone(),
                lib_name: "TestLib".into(),
                name: "InBlk".into(),
                schematic_text: plan.schematic_text.clone(),
                is_update: true,
                allow_overwrite: true,
                expected_stamp: Some(stamp.clone()),
                allow_nested_sheets: true,
                expected_subsheet_targets: plan.expected_targets.clone(),
                ancestor_files: ancestors.clone(),
                ..Default::default()
            },
            Some(SaveBlockFault::WriteJson),
        )
        .unwrap_err();
        assert!(
            err_fault.message().contains("injected write_json failure"),
            "{}",
            err_fault.message()
        );
        assert_eq!(fs::read(&inblk_sch_path).unwrap(), old_sch_bytes);

        // Succeed with real save
        let (_, stamp2) = load_fresh_with_stamp(&load_block_entry(
            "TestLib",
            "InBlk",
            inblk_dir.clone(),
            false,
        ))
        .unwrap();
        let out = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib_dir.clone(),
            lib_name: "TestLib".into(),
            name: "InBlk".into(),
            schematic_text: plan.schematic_text.clone(),
            is_update: true,
            allow_overwrite: true,
            expected_stamp: Some(stamp2),
            allow_nested_sheets: true,
            expected_subsheet_targets: plan.expected_targets.clone(),
            ancestor_files: ancestors.clone(),
            ..Default::default()
        })
        .unwrap();
        let saved_blk = fs::read_to_string(&out.sch_path).unwrap();
        assert!(saved_blk.contains(r#""47k""#));

        // 3. Place the updated block a SECOND time: all 4 sub-sheets resolve with zero missing!
        let placed2 = crate::engine::imported_design_block(
            &saved_blk,
            &out.sch_path,
            &dest_sch,
            20260306,
            &place_opts,
        )
        .unwrap();
        let clip2_tree = super::super::sexpr::parse(&placed2.clip).unwrap();
        let missing2 = super::super::design_block_sheet::find_missing_subsheets(
            &dest_sch,
            &ancestors,
            &open_texts,
            Some(&clip2_tree),
        );
        assert!(missing2.is_empty(), "second placement must resolve all children: {missing2:?}");
        assert!(placed2.clip.contains("TestLib.kicad_blocks/InBlk.kicad_block/sub.kicad_sch"));
        assert!(placed2.clip.contains(r#"(property "Sheetfile" "child.kicad_sch""#));
        assert!(placed2.clip.contains(r#"(property "Sheetfile" "${BLOCKS}/var_sub.kicad_sch""#));
        assert!(placed2.clip.contains(&format!(r#"(property "Sheetfile" "{abs_str}""#)));

        // 4. Missing child detection + keeping missing name unchanged on partial save
        let missing_demo = r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "0000") (paper "A4")
            (lib_symbols)
            (sheet (at 114 91) (size 15 12) (uuid "m-sh")
                (property "Sheetname" "Gone" (at 114 90 0))
                (property "Sheetfile" "missing_child.kicad_sch" (at 114 104 0)))
            (group "MissGrp" (uuid "m-grp") (members "m-sh"))
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no))"#;
        let PreparedSelection::Items { schematic_text: miss_text, .. } =
            prepare_selection_schematic(missing_demo, &["m-grp".into()], None).unwrap()
        else {
            panic!("expected Items");
        };
        let miss_plan = rewrite_block_subsheet_paths(
            &miss_text,
            &dest_sch,
            &ancestors,
            &open_texts,
            &inblk_dir,
        )
        .unwrap();
        assert_eq!(miss_plan.missing_files, vec!["missing_child.kicad_sch".to_string()]);
        assert!(
            miss_plan
                .schematic_text
                .contains(r#"(property "Sheetfile" "../../missing_child.kicad_sch""#),
            "missing plain relative Sheetfile must be rewritten relative to block_dir: {}",
            miss_plan.schematic_text
        );
        assert_eq!(
            miss_plan.expected_targets,
            vec![("../../missing_child.kicad_sch".to_string(), proj.join("missing_child.kicad_sch"))]
        );

        // 5. All child & grandchild files kept byte- and mtime-identical, and no extra child copied into block!
        let mut blk_entries: Vec<String> = fs::read_dir(&inblk_dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        blk_entries.sort();
        assert_eq!(blk_entries, vec!["InBlk.json", "InBlk.kicad_sch", "sub.kicad_sch"]);
        for (p, (old_bytes, old_mtime)) in &before_children {
            assert_eq!(&fs::read(p).unwrap(), old_bytes, "child bytes changed: {}", p.display());
            assert_eq!(
                &fs::metadata(p).unwrap().modified().unwrap(),
                old_mtime,
                "child mtime changed: {}",
                p.display()
            );
        }

        // 6. Status note for in-block-only child vs single external project child
        assert_eq!(
            subsheet_save_status_note(1, &[]),
            Some("Referenced child sheets are not copied.".into())
        );
        assert_eq!(
            subsheet_save_status_note(1, &["child.kicad_sch".into()]),
            Some("The block uses child.kicad_sch. This file is not copied.".into())
        );
        assert_eq!(
            subsheet_save_status_note(2, &["a.kicad_sch".into(), "b.kicad_sch".into()]),
            Some("The block uses a.kicad_sch, b.kicad_sch. These files are not copied.".into())
        );

        // 7. Cross-drive Windows relative_path_between falls back to absolute path
        let cross = relative_path_between(
            Path::new("C:\\proj\\Lib.kicad_blocks\\Blk.kicad_block"),
            Path::new("D:\\shared\\sub.kicad_sch"),
        );
        assert_eq!(cross, "D:/shared/sub.kicad_sch");
    }

    #[test]
    fn c1d_missing_plain_relative_cases_case_mismatch_and_subfolder_source() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path();
        fs::write(
            proj.join("demo.kicad_pro"),
            r#"{"meta":{"filename":"demo.kicad_pro","version":1},"text_variables":{"BLOCKS":"blocks"}}"#,
        )
        .unwrap();
        fs::create_dir_all(proj.join("blocks")).unwrap();
        fs::create_dir_all(proj.join("sheets")).unwrap();
        let lib_dir = proj.join("TestLib.kicad_blocks");
        let inblk_dir = lib_dir.join("InBlk.kicad_block");
        fs::create_dir_all(&inblk_dir).unwrap();
        let dest_sch = proj.join("demo.kicad_sch");
        fs::write(
            &dest_sch,
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "0000") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        )
        .unwrap();
        let ancestors = vec![dest_sch.clone()];
        let open_texts = std::collections::HashMap::new();

        // Point 1a: InBlk placed with block-local sub.kicad_sch temporarily gone -> partial save
        // writes "sub.kicad_sch" (NOT doubled path); when sub.kicad_sch returns, placing InBlk finds it!
        let missing_inblk_demo = r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "0000") (paper "A4")
            (lib_symbols)
            (sheet (at 114 91) (size 15 12) (uuid "a-sh")
                (property "Sheetname" "Child" (at 114 90 0))
                (property "Sheetfile" "TestLib.kicad_blocks/InBlk.kicad_block/sub.kicad_sch" (at 114 104 0)))
            (group "InBlk" (uuid "a-grp") (lib_id "TestLib:InBlk") (members "a-sh"))
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no))"#;
        let PreparedSelection::Items { schematic_text: t1a, .. } =
            prepare_selection_schematic(missing_inblk_demo, &["a-grp".into()], Some("TestLib:InBlk"))
                .unwrap()
        else {
            panic!("expected Items");
        };
        let p1a = rewrite_block_subsheet_paths(&t1a, &dest_sch, &ancestors, &open_texts, &inblk_dir)
            .unwrap();
        assert_eq!(p1a.missing_files.len(), 1);
        assert!(
            p1a.schematic_text
                .contains(r#"(property "Sheetfile" "sub.kicad_sch""#),
            "1a must rewrite missing block-local child to sub.kicad_sch: {}",
            p1a.schematic_text
        );
        let (_, stamp1a) = load_fresh_with_stamp(&load_block_entry(
            "TestLib",
            "InBlk",
            inblk_dir.clone(),
            false,
        ))
        .unwrap();
        let out1a = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib_dir.clone(),
            lib_name: "TestLib".into(),
            name: "InBlk".into(),
            schematic_text: p1a.schematic_text.clone(),
            is_update: false,
            allow_overwrite: true,
            expected_stamp: Some(stamp1a),
            allow_nested_sheets: true,
            expected_subsheet_targets: p1a.expected_targets.clone(),
            ancestor_files: ancestors.clone(),
            ..Default::default()
        })
        .unwrap();
        // Now restore sub.kicad_sch and place InBlk again -> zero missing!
        fs::write(
            inblk_dir.join("sub.kicad_sch"),
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "1111") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        )
        .unwrap();
        let placed1a = crate::engine::imported_design_block(
            &fs::read_to_string(&out1a.sch_path).unwrap(),
            &out1a.sch_path,
            &dest_sch,
            20260306,
            &crate::engine::DesignBlockPlaceOptions {
                lib_id: "TestLib:InBlk".into(),
                block_name: "InBlk".into(),
                place_as_group: true,
                keep_annotations: false,
                auto_annotate: false,
                existing_groups: HashSet::new(),
            },
        )
        .unwrap();
        let m1a = super::super::design_block_sheet::find_missing_subsheets(
            &dest_sch,
            &ancestors,
            &open_texts,
            Some(&super::super::sexpr::parse(&placed1a.clip).unwrap()),
        );
        assert!(m1a.is_empty(), "restored sub.kicad_sch must be found: {m1a:?}");

        // Point 1b: Project's own "sub.kicad_sch" is missing, while InBlk.kicad_block/sub.kicad_sch
        // EXISTS on disk -> partial save MUST write "../../sub.kicad_sch" (never silently hijack InBlk's sub.kicad_sch!).
        let hijacked_demo = r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "0000") (paper "A4")
            (lib_symbols)
            (sheet (at 114 91) (size 15 12) (uuid "b-sh")
                (property "Sheetname" "ProjSub" (at 114 90 0))
                (property "Sheetfile" "sub.kicad_sch" (at 114 104 0)))
            (group "InBlk" (uuid "b-grp") (lib_id "TestLib:InBlk") (members "b-sh"))
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no))"#;
        let PreparedSelection::Items { schematic_text: t1b, .. } =
            prepare_selection_schematic(hijacked_demo, &["b-grp".into()], Some("TestLib:InBlk"))
                .unwrap()
        else {
            panic!("expected Items");
        };
        let p1b = rewrite_block_subsheet_paths(&t1b, &dest_sch, &ancestors, &open_texts, &inblk_dir)
            .unwrap();
        assert_eq!(p1b.missing_files, vec!["sub.kicad_sch".to_string()]);
        assert!(
            p1b.schematic_text
                .contains(r#"(property "Sheetfile" "../../sub.kicad_sch""#),
            "1b must point to project root ../../sub.kicad_sch, not block-local sub.kicad_sch: {}",
            p1b.schematic_text
        );
        assert_eq!(
            p1b.expected_targets,
            vec![("../../sub.kicad_sch".to_string(), proj.join("sub.kicad_sch"))]
        );

        // Point 3: Case mismatch on Linux: ${BLOCKS}/Sub.kicad_sch with only blocks/sub.kicad_sch on disk.
        // Must warn (on case-sensitive FS) AND partial save must succeed without verification refusing!
        fs::write(
            proj.join("blocks/sub.kicad_sch"),
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "2222") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        )
        .unwrap();
        let case_demo = r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "0000") (paper "A4")
            (lib_symbols)
            (sheet (at 114 91) (size 15 12) (uuid "c-sh")
                (property "Sheetname" "CaseVar" (at 114 90 0))
                (property "Sheetfile" "${BLOCKS}/Sub.kicad_sch" (at 114 104 0)))
            (group "CaseBlk" (uuid "c-grp") (members "c-sh"))
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no))"#;
        let PreparedSelection::Items { schematic_text: tc, .. } =
            prepare_selection_schematic(case_demo, &["c-grp".into()], None).unwrap()
        else {
            panic!("expected Items");
        };
        let case_dir = lib_dir.join("CaseBlk.kicad_block");
        let pc = rewrite_block_subsheet_paths(&tc, &dest_sch, &ancestors, &open_texts, &case_dir)
            .unwrap();
        #[cfg(target_os = "linux")]
        assert_eq!(pc.missing_files.len(), 1);
        let out_c = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib_dir.clone(),
            lib_name: "TestLib".into(),
            name: "CaseBlk".into(),
            schematic_text: pc.schematic_text.clone(),
            is_update: false,
            allow_overwrite: false,
            allow_nested_sheets: true,
            expected_subsheet_targets: pc.expected_targets.clone(),
            ancestor_files: ancestors.clone(),
            ..Default::default()
        })
        .expect("partial save of case-mismatched ${BLOCKS}/Sub.kicad_sch must succeed");
        assert!(
            fs::read_to_string(&out_c.sch_path)
                .unwrap()
                .contains(r#"(property "Sheetfile" "${BLOCKS}/Sub.kicad_sch""#)
        );

        // Subfolder source sheet: sheets/a.kicad_sch referencing "b.kicad_sch" and "../c.kicad_sch",
        // saved into TestLib.kicad_blocks/SubSrc.kicad_block/, then placed on BOTH root demo.kicad_sch
        // AND back on sheets/a.kicad_sch!
        let sheet_a = proj.join("sheets/a.kicad_sch");
        let sheet_b = proj.join("sheets/b.kicad_sch");
        let sheet_c = proj.join("c.kicad_sch");
        fs::write(
            &sheet_b,
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "3333") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        )
        .unwrap();
        fs::write(
            &sheet_c,
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "4444") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        )
        .unwrap();
        let a_text = r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "5555") (paper "A4")
            (lib_symbols)
            (sheet (at 114 91) (size 15 12) (uuid "s-b")
                (property "Sheetname" "B" (at 114 90 0))
                (property "Sheetfile" "b.kicad_sch" (at 114 104 0)))
            (sheet (at 135 91) (size 15 12) (uuid "s-c")
                (property "Sheetname" "C" (at 135 90 0))
                (property "Sheetfile" "../c.kicad_sch" (at 135 104 0)))
            (group "SubSrc" (uuid "s-grp") (members "s-b" "s-c"))
            (sheet_instances (path "/" (page "1")))
            (embedded_fonts no))"#;
        fs::write(&sheet_a, a_text).unwrap();
        let sub_ancestors = vec![sheet_a.clone(), dest_sch.clone()];
        let sub_dir = lib_dir.join("SubSrc.kicad_block");
        let PreparedSelection::Items { schematic_text: ts, .. } =
            prepare_selection_schematic(a_text, &["s-grp".into()], None).unwrap()
        else {
            panic!("expected Items");
        };
        let ps = rewrite_block_subsheet_paths(&ts, &sheet_a, &sub_ancestors, &open_texts, &sub_dir)
            .unwrap();
        assert!(ps.missing_files.is_empty(), "{:?}", ps.missing_files);
        assert!(ps.schematic_text.contains(r#"(property "Sheetfile" "../../sheets/b.kicad_sch""#));
        assert!(ps.schematic_text.contains(r#"(property "Sheetfile" "../../c.kicad_sch""#));
        let out_s = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib_dir.clone(),
            lib_name: "TestLib".into(),
            name: "SubSrc".into(),
            schematic_text: ps.schematic_text.clone(),
            is_update: false,
            allow_overwrite: false,
            allow_nested_sheets: true,
            expected_subsheet_targets: ps.expected_targets.clone(),
            ancestor_files: sub_ancestors.clone(),
            ..Default::default()
        })
        .unwrap();
        let saved_s = fs::read_to_string(&out_s.sch_path).unwrap();
        let opts_s = crate::engine::DesignBlockPlaceOptions {
            lib_id: "TestLib:SubSrc".into(),
            block_name: "SubSrc".into(),
            place_as_group: true,
            keep_annotations: false,
            auto_annotate: false,
            existing_groups: HashSet::new(),
        };
        // Place on root demo.kicad_sch
        let on_root = crate::engine::imported_design_block(&saved_s, &out_s.sch_path, &dest_sch, 20260306, &opts_s).unwrap();
        assert!(super::super::design_block_sheet::find_missing_subsheets(
            &dest_sch,
            &ancestors,
            &open_texts,
            Some(&super::super::sexpr::parse(&on_root.clip).unwrap()),
        ).is_empty());
        assert!(on_root.clip.contains(r#"(property "Sheetfile" "sheets/b.kicad_sch""#));
        assert!(on_root.clip.contains(r#"(property "Sheetfile" "c.kicad_sch""#));
        // Place back on sheets/a.kicad_sch
        let on_sub = crate::engine::imported_design_block(&saved_s, &out_s.sch_path, &sheet_a, 20260306, &opts_s).unwrap();
        assert!(super::super::design_block_sheet::find_missing_subsheets(
            &sheet_a,
            &sub_ancestors,
            &open_texts,
            Some(&super::super::sexpr::parse(&on_sub.clip).unwrap()),
        ).is_empty());
        assert!(on_sub.clip.contains(r#"(property "Sheetfile" "b.kicad_sch""#));
        assert!(on_sub.clip.contains(r#"(property "Sheetfile" "../c.kicad_sch""#));
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn c1d_save_selection_unlinked_group_with_subsheet_and_undo_reverts_link_only() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path();
        fs::write(
            proj.join("demo.kicad_pro"),
            r#"{"meta":{"filename":"demo.kicad_pro","version":1},"text_variables":{}}"#,
        )
        .unwrap();
        let lib_dir = proj.join("TestLib.kicad_blocks");
        fs::create_dir_all(&lib_dir).unwrap();
        let child_p = proj.join("child.kicad_sch");
        fs::write(
            &child_p,
            r#"(kicad_sch (version 20260306) (generator "eeschema") (uuid "c1d00000-0000-4000-8000-000000000000") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#,
        )
        .unwrap();
        let child_before = fs::read(&child_p).unwrap();
        let child_mtime = fs::metadata(&child_p).unwrap().modified().unwrap();

        let demo_p = proj.join("demo.kicad_sch");
        let demo_txt = r#"(kicad_sch
	(version 20260306) (generator "eeschema") (generator_version "10.99")
	(uuid "c1d10000-0000-4000-8000-000000000000") (paper "A4")
	(lib_symbols)
	(wire (pts (xy 101.6 96.52) (xy 101.6 91.44)) (stroke (width 0) (type default)) (uuid "c1d10000-0000-4000-8000-000000000001"))
	(sheet (at 114.3 91.44) (size 15.24 12.7) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)
		(stroke (width 0.1524) (type solid)) (fill (color 0 0 0 0.0000)) (uuid "c1d10000-0000-4000-8000-000000000020")
		(property "Sheetname" "Child" (at 114.3 90.7284 0) (effects (font (size 1.27 1.27))))
		(property "Sheetfile" "child.kicad_sch" (at 114.3 104.7246 0) (effects (font (size 1.27 1.27))))
	)
	(group "UnlGrp" (uuid "c1d10000-0000-4000-8000-000000000099")
		(members "c1d10000-0000-4000-8000-000000000001" "c1d10000-0000-4000-8000-000000000020")
	)
	(sheet_instances (path "/" (page "1")))
	(embedded_fonts no)
)
"#;
        fs::write(&demo_p, demo_txt).unwrap();
        let mut doc = crate::engine::Document::open(&demo_p)
            .expect("open schematic with real Blood library");
        let live_before = doc.text().unwrap();
        let PreparedSelection::Items {
            schematic_text,
            outer_group_uuid,
            outer_group_has_link,
            ..
        } = prepare_selection_schematic(
            &live_before,
            &["c1d10000-0000-4000-8000-000000000099".into()],
            None,
        )
        .unwrap()
        else {
            panic!("expected Items");
        };
        assert_eq!(
            outer_group_uuid.as_deref(),
            Some("c1d10000-0000-4000-8000-000000000099")
        );
        assert!(!outer_group_has_link);

        let blk_dir = lib_dir.join("UnlGrp.kicad_block");
        let ancestors = vec![demo_p.clone()];
        let open_texts = std::collections::HashMap::new();
        let plan = rewrite_block_subsheet_paths(&schematic_text, &demo_p, &ancestors, &open_texts, &blk_dir)
            .unwrap();
        let out = save_schematic_design_block(&SaveSchBlockRequest {
            lib_dir: lib_dir.clone(),
            lib_name: "TestLib".into(),
            name: "UnlGrp".into(),
            schematic_text: plan.schematic_text.clone(),
            is_update: false,
            allow_overwrite: false,
            allow_nested_sheets: true,
            expected_subsheet_targets: plan.expected_targets.clone(),
            ancestor_files: ancestors,
            ..Default::default()
        })
        .unwrap();
        assert!(
            fs::read_to_string(&out.sch_path)
                .unwrap()
                .contains(r#"(property "Sheetfile" "../../child.kicad_sch""#)
        );

        // Link the unlinked group on the schematic (single undo step)
        doc.group_op(crate::engine::GroupOp::DesignBlockLink {
            group_uuid: "c1d10000-0000-4000-8000-000000000099".into(),
            lib_id: "TestLib:UnlGrp".into(),
        })
        .unwrap();
        assert!(doc.text().unwrap().contains(r#"(lib_id "TestLib:UnlGrp")"#));

        // 1-step Undo removes the link on the schematic; child file unchanged; block stays in library!
        doc.undo().unwrap();
        assert!(!doc.text().unwrap().contains(r#"(lib_id "TestLib:UnlGrp")"#));
        assert_eq!(doc.text().unwrap(), live_before);
        assert!(out.sch_path.is_file());
        assert_eq!(fs::read(&child_p).unwrap(), child_before);
        assert_eq!(fs::metadata(&child_p).unwrap().modified().unwrap(), child_mtime);
    }
}
