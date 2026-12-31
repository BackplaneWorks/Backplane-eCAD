//! Exports are written to a folder beside their destination and moved into place when they are
//! whole: one that fails or is cancelled leaves the earlier files as they were.
use crate::nng::progress::Job;
use std::{fs, io, path::{Path, PathBuf}, sync::Mutex};

/// The file that `to` leads to when it is a link, else `to`.
pub(super) fn real(to: &Path) -> io::Result<PathBuf> {
    if to.is_symlink() { to.canonicalize() } else { Ok(to.into()) }
}

/// Moves a file over `to` in one step, also when a link led to another disk.
pub(super) fn put(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() && to.is_file() {
        return Err(io::Error::other("cannot replace a file with a folder"));
    }
    match fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            let near = tempfile::Builder::new().prefix(".kb-export-").tempfile_in(to.parent().unwrap_or(Path::new(".")))?.into_temp_path();
            fs::copy(from, &near)?;
            near.persist(to).map_err(|e| e.error)
        }
        done => done,
    }
}

/// Lets `make` write into an empty folder in `dir`, then puts its files into `dir`, all or none.
/// Others in `dir` stay as they are.
pub(super) fn export(dir: &Path, job: &Job, make: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    let stage = tempfile::Builder::new().prefix(".kb-export-").tempdir_in(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (new, old) = (stage.path().join("new"), stage.path().join("old"));
    for d in [&new, &old] {
        fs::create_dir(d).map_err(|e| format!("{}: {e}", d.display()))?;
    }
    // What the exporter says names the folder that is about to go.
    make(&new).map_err(|e| e.replace(&*new.to_string_lossy(), &dir.to_string_lossy()))?;
    let mut names = vec![];
    for one in fs::read_dir(&new).map_err(|e| e.to_string())? {
        names.push(PathBuf::from(one.map_err(|e| e.to_string())?.file_name()));
    }
    names.sort();
    // Two panes may export to one folder.
    static PUBLISH: Mutex<()> = Mutex::new(());
    let _turn = PUBLISH.lock().unwrap_or_else(|e| e.into_inner());
    if !job.keep() {
        return Err(crate::nng::progress::STOPPED.into());
    }
    // Where each goes: a link stays one, and the file it leads to is replaced.
    let mut places = vec![];
    let mut taken = std::collections::HashMap::new();
    for name in &names {
        let mut to = dir.join(name);
        let wrong = |e: io::Error| format!("{}: {e}", dir.join(name).display());
        match to.symlink_metadata() {
            Ok(m) => {
                if m.is_symlink() {
                    to = real(&to).map_err(wrong)?;
                }
                let m = to.metadata().map_err(wrong)?;
                if !m.is_file() {
                    return Err(format!("{} is {}", dir.join(name).display(), if m.is_dir() { "a folder" } else { "not a file" }));
                }
                if let Some(other) = taken.insert(to.canonicalize().map_err(wrong)?, name) {
                    return Err(format!("{} and {} are the same file", dir.join(other).display(), dir.join(name).display()));
                }
                fs::copy(&to, old.join(name)).map_err(wrong)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(wrong(e)),
        }
        places.push(to);
    }
    for (i, name) in names.iter().enumerate() {
        let Err(why) = put(&new.join(name), &places[i]) else { continue };
        let undo = |i: usize| if old.join(&names[i]).exists() { put(&old.join(&names[i]), &places[i]) } else { fs::remove_file(&places[i]) };
        let lost: Vec<_> = (0..i).filter(|i| undo(*i).is_err()).map(|i| names[i].display().to_string()).collect();
        let why = format!("{}: {why}", places[i].display());
        if lost.is_empty() {
            return Err(why);
        }
        return Err(format!("{why}. Could not put back {}; the earlier files are in {}", lost.join(", "), stage.keep().join("old").display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nng::{events::{Queue, Teller}, progress::STOPPED};
    use std::sync::Arc;

    fn job() -> Job {
        Teller::new(Arc::new(Queue::default())).job(None, "Export", true)
    }
    fn write(names: &'static [&'static str], text: &'static str) -> impl FnOnce(&Path) -> Result<(), String> {
        move |to| names.iter().try_for_each(|n| fs::write(to.join(n), text)).map_err(|e| e.to_string())
    }
    /// The files there and what is in them.
    fn holds(dir: &Path) -> Vec<(String, String)> {
        let mut all: Vec<_> = fs::read_dir(dir).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name().into_string().unwrap(), fs::read_to_string(e.path()).unwrap_or("folder".into()))).collect();
        all.sort();
        all
    }
    fn is(dir: &Path, want: &[(&str, &str)]) {
        assert_eq!(holds(dir), want.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>());
    }

    #[test]
    fn exports_that_share_a_folder_leave_each_other_alone() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.kicad_pcb"), "board").unwrap();
        export(dir.path(), &job(), write(&["a.gbr", "b.gbr"], "1")).unwrap();
        export(dir.path(), &job(), write(&["a.drl"], "2")).unwrap();
        export(dir.path(), &job(), write(&["a.gbr", "b.gbr"], "3")).unwrap();
        is(dir.path(), &[("a.drl", "2"), ("a.gbr", "3"), ("a.kicad_pcb", "board"), ("b.gbr", "3")]);
    }

    #[test]
    fn a_failed_or_cancelled_export_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.pdf"), "good").unwrap();
        let before = [("a.pdf", "good")];
        let failed = export(dir.path(), &job(), |to| { fs::write(to.join("a.pdf"), "ha").unwrap(); Err(format!("no {}", to.join("a.pdf").display())) });
        assert_eq!(failed.unwrap_err(), format!("no {}", dir.path().join("a.pdf").display()));
        is(dir.path(), &before);
        let queue = Arc::new(Queue::default());
        let job = Teller::new(queue.clone()).job(None, "Export", true);
        // It was asked while the last bytes were written.
        let stopped = export(dir.path(), &job, |to| { fs::write(to.join("a.pdf"), "new").unwrap(); assert!(queue.cancel(1)); Ok(()) });
        assert_eq!(stopped.unwrap_err(), STOPPED);
        is(dir.path(), &before);
    }

    #[test]
    fn a_file_that_cannot_be_placed_takes_the_others_back() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("b.gbr"), "old").unwrap();
        // The third cannot be placed, after a new file and a replaced one.
        let late = |to: &Path| {
            write(&["a.gbr", "b.gbr"], "new")(to)?;
            fs::create_dir(to.join("c.gbr")).map_err(|e| e.to_string())?;
            fs::write(dir.path().join("c.gbr"), "old").map_err(|e| e.to_string())
        };
        // A folder can't take a file's place.
        assert!(export(dir.path(), &job(), late).unwrap_err().contains("c.gbr"));
        is(dir.path(), &[("b.gbr", "old"), ("c.gbr", "old")]);
        fs::remove_file(dir.path().join("c.gbr")).unwrap();
        fs::create_dir(dir.path().join("c.gbr")).unwrap();
        assert!(export(dir.path(), &job(), write(&["b.gbr", "c.gbr"], "new")).unwrap_err().ends_with("is a folder"));
        is(dir.path(), &[("b.gbr", "old"), ("c.gbr", "folder")]);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_file_stays_linked() {
        a_link_into(tempfile::tempdir().unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_linked_on_another_disk_is_written_there() {
        use std::os::unix::fs::MetadataExt;
        let (Ok(far), near) = (tempfile::tempdir_in("/dev/shm"), tempfile::tempdir().unwrap()) else { return };
        if far.path().metadata().unwrap().dev() == near.path().metadata().unwrap().dev() {
            return eprintln!("one disk only, not tested");
        }
        a_link_into(far);
    }

    #[cfg(unix)]
    fn a_link_into(far: tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let (link, real) = (dir.path().join("b.gbr"), far.path().join("real.gbr"));
        fs::write(&real, "old").unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let linked = |text: &str| {
            assert_eq!(fs::read_link(&link).unwrap(), real);
            assert_eq!(fs::read_to_string(&real).unwrap(), text);
        };
        let late = |to: &Path| {
            write(&["a.gbr", "b.gbr"], "new")(to)?;
            fs::create_dir(to.join("c")).map_err(|e| e.to_string())?;
            fs::write(dir.path().join("c"), "old").map_err(|e| e.to_string())
        };
        assert!(export(dir.path(), &job(), late).is_err());
        linked("old");
        assert!(!dir.path().join("a.gbr").exists());
        export(dir.path(), &job(), write(&["a.gbr", "b.gbr"], "new")).unwrap();
        linked("new");
        let one = dir.path().join("one");
        fs::write(&one, "one").unwrap();
        put(&one, &super::real(&link).unwrap()).unwrap();
        linked("one");
        assert_eq!(fs::read_dir(far.path()).unwrap().count(), 1);
        // A link that leads nowhere is refused before anything is placed.
        fs::remove_file(&real).unwrap();
        assert!(export(dir.path(), &job(), write(&["a.gbr", "b.gbr"], "3")).is_err());
        assert_eq!(fs::read_to_string(dir.path().join("a.gbr")).unwrap(), "new");
    }

    #[cfg(unix)]
    #[test]
    fn two_outputs_that_lead_to_one_file_are_refused() {
        let dir = tempfile::tempdir_in(".").unwrap();
        // A folder named from the working directory, and a link with an absolute target.
        let near = Path::new(dir.path().file_name().unwrap());
        fs::write(near.join("a.gbr"), "old").unwrap();
        std::os::unix::fs::symlink(near.canonicalize().unwrap().join("a.gbr"), near.join("b.gbr")).unwrap();
        let both = |to: &Path| fs::write(to.join("a.gbr"), "front").and_then(|_| fs::write(to.join("b.gbr"), "back")).map_err(|e| e.to_string());
        assert!(export(near, &job(), both).unwrap_err().ends_with("are the same file"));
        is(near, &[("a.gbr", "old"), ("b.gbr", "old")]);
        assert!(near.join("b.gbr").is_symlink());
    }
}
