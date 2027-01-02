//! What a file had in it when it was read or written here, by its stamp. A branch switched back and forth, a copy or `touch` gives a
//! file another time and number but the same bytes, and that is no change.
use super::Stamp;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, fs, path::Path, sync::Mutex};

type Sum = [u8; 32];
#[derive(Clone, Copy, PartialEq)]
enum Seen {
    /// Another thread reads it.
    Reading,
    /// It could not be read as it was at that stamp.
    Lost,
    Has(Sum),
}
/// The files seen lately. One that is forgotten is asked about as if it had changed.
static SEEN: Mutex<Option<HashMap<Stamp, Seen>>> = Mutex::new(None);
const MOST: usize = 4096;

fn seen(stamp: Stamp) -> Option<Seen> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).as_ref()?.get(&stamp).copied()
}
fn note(stamp: Stamp, seen: Seen) {
    let mut all = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    if all.len() >= MOST {
        all.clear();
    }
    all.insert(stamp, seen);
}

/// The bytes written here as the file with this stamp.
pub(super) fn wrote(stamp: Option<Stamp>, bytes: &[u8]) {
    if let Some(stamp) = stamp {
        note(stamp, Seen::Has(Sha256::digest(bytes).into()));
    }
}
/// The file as it is now, if it still is the one with this stamp.
pub(super) fn read(path: &Path, stamp: Option<Stamp>) {
    let Some(stamp) = stamp.filter(|&s| !matches!(seen(s), Some(Seen::Has(_)))) else { return };
    let sum = fs::read(path).ok().filter(|_| Stamp::of(path) == Some(stamp)).map(|b| Sha256::digest(&b).into());
    note(stamp, sum.map_or(Seen::Lost, Seen::Has));
}
/// The same on a thread of its own, unless it is known or being read.
pub(super) fn read_soon(path: &Path, stamp: Stamp) {
    if seen(stamp).is_none() {
        note(stamp, Seen::Reading);
        let path = path.to_owned();
        std::thread::spawn(move || read(&path, Some(stamp)));
    }
}

/// Whether the file that is `now` at `path` has the bytes of the one that was `then`. It reads the file, once, when only the size
/// does not tell.
pub(super) fn same(path: &Path, then: Stamp, now: Stamp) -> bool {
    let Some(Seen::Has(was)) = seen(then).filter(|_| then.0 == now.0) else { return false };
    read(path, Some(now));
    seen(now) == Some(Seen::Has(was))
}
/// The same without waiting for the disk: `None` until a thread of its own has read the file.
pub(super) fn same_soon(path: &Path, then: Stamp, now: Stamp) -> Option<bool> {
    let Some(Seen::Has(was)) = seen(then).filter(|_| then.0 == now.0) else { return Some(false) };
    match seen(now) {
        Some(Seen::Reading) => None,
        Some(seen) => Some(seen == Seen::Has(was)),
        None => {
            read_soon(path, now);
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_with_the_same_bytes_is_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("f");
        let put = |text: &str| {
            let new = dir.path().join("new");
            fs::write(&new, text).unwrap();
            fs::rename(&new, &path).unwrap();
            let at = std::time::SystemTime::now() + std::time::Duration::from_secs(5 + text.len() as u64);
            fs::File::options().write(true).open(&path).unwrap().set_modified(at).unwrap();
            Stamp::of(&path).unwrap()
        };
        fs::write(&path, "one").unwrap();
        let first = Stamp::of(&path).unwrap();
        let again = put("one");
        assert!(first != again && !same(&path, first, again), "what it had before is not known");
        read(&path, Some(again));
        fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        let touched = Stamp::of(&path).unwrap();
        assert!(touched != again && same(&path, again, touched));
        // other bytes of the same size
        let other = put("two");
        assert!(!same(&path, again, other));
        // and without waiting
        let back = put("one");
        let soon = loop {
            if let Some(same) = same_soon(&path, again, back) { break same }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        assert!(soon);
        assert_eq!(same_soon(&path, again, put("longer")), Some(false));
        // replaced before it was read
        let gone = put("one");
        put("two");
        assert!(!same(&path, again, gone));
    }
}
