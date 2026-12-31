//! Board construction belongs to the open document, including detached views.
//! Keep the complete companion bytes at each step so undo preserves other tools' data.
use super::*;
use serde_json::json;

type Bytes = Option<Arc<[u8]>>;

#[derive(Default)]
pub(super) struct Construction {
    current: Bytes,
    parsed: Arc<Value>,
    saved: Bytes,
    past: Vec<Bytes>,
    future: Vec<Bytes>,
    order: steps::Steps,
}

fn companion(board: &Path) -> PathBuf {
    let mut name = board.as_os_str().to_owned();
    name.push(".backplane.json");
    name.into()
}

fn read(path: &Path) -> Result<Bytes, String> {
    match fs::read(path) {
        Ok(data) => Ok(Some(data.into())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Reading {}: {e}", path.display())),
    }
}

// A companion first created during this save must never replace a racing writer's file.
fn create_companion(file: &Path, data: &[u8]) -> io::Result<()> {
    let staged = stage(file, data)?;
    fs::hard_link(&staged.tmp, file)
}

fn metadata(raw: &Bytes) -> Result<Value, String> {
    let Some(bytes) = raw else {
        return Ok(json!({"format":"backplane-kicad-metadata","version":1,"items":{"root":{}}}));
    };
    let data: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("Invalid board metadata: {e}"))?;
    if data["format"] != "backplane-kicad-metadata"
        || data["version"] != 1
        || !data["items"].is_object()
        || data["items"].get("root").is_some_and(|v| !v.is_object())
        || data["items"]["root"]
            .get("board_structure")
            .is_some_and(|v| !v.is_object())
    {
        return Err("Invalid or unsupported board metadata. The file was left untouched.".into());
    }
    Ok(data)
}

impl Construction {
    fn load(board: &Path) -> Result<Self, String> {
        let current = read(&companion(board))?;
        let parsed = Arc::new(metadata(&current)?["items"]["root"]["board_structure"].clone());
        Ok(Self {
            parsed,
            saved: current.clone(),
            current,
            ..Self::default()
        })
    }

    fn change(&mut self, before: &Value, after: &Value) -> Result<(), String> {
        let mut data = metadata(&self.current)?;
        let value = &mut data["items"]["root"]["board_structure"];
        if value != before {
            return Err("Board structure changed in another view. Reopen the tool.".into());
        }
        if value == after {
            return Ok(());
        }
        *value = after.clone();
        let mut bytes = serde_json::to_vec_pretty(&data).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        self.parsed = Arc::new(after.clone());
        self.past.push(self.current.replace(bytes.into()));
        self.future.clear();
        self.order.edit(0);
        Ok(())
    }

    fn replay(&mut self, redo: bool) -> Result<(), String> {
        let (from, to) = if redo {
            (&mut self.future, &mut self.past)
        } else {
            (&mut self.past, &mut self.future)
        };
        let next = from.pop().ok_or("No board structure edit to replay")?;
        self.parsed = Arc::new(metadata(&next)?["items"]["root"]["board_structure"].clone());
        to.push(std::mem::replace(&mut self.current, next));
        self.order.replay(redo, 0, 0);
        Ok(())
    }
}

impl Document {
    pub(crate) fn board_structure(&self) -> Result<Value, String> {
        Ok(self.structure_snapshot()?.as_ref().clone())
    }

    pub(crate) fn structure_snapshot(&self) -> Result<Arc<Value>, String> {
        let mut shared = self.place.structure.lock().unwrap();
        if shared.is_none() {
            *shared = Some(Construction::load(self.path())?);
        }
        Ok(shared.as_ref().unwrap().parsed.clone())
    }

    pub(crate) fn change_structure(&mut self, before: &Value, after: &Value) -> Result<(), String> {
        let _turn = self.turn()?;
        self.board_structure()?;
        self.place
            .structure
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .change(before, after)?;
        agents::ring();
        Ok(())
    }

    pub(crate) fn user_step(&self, redo: bool) -> Option<u64> {
        let shared = self.place.structure.lock().unwrap();
        match shared.as_ref() {
            Some(s) => steps::due([&self.steps, &s.order].into_iter(), redo),
            None => self.steps.at(redo),
        }
    }

    pub(super) fn replay_structure(&mut self, redo: bool) -> Result<bool, String> {
        let mut shared = self.place.structure.lock().unwrap();
        let Some(s) = shared.as_mut() else {
            return Ok(false);
        };
        let step = steps::due([&self.steps, &s.order].into_iter(), redo);
        if step.is_none() && redo {
            return Err("Redo history entry not found".into());
        }
        if step.is_none() || step != s.order.at(redo) {
            return Ok(false);
        }
        s.replay(redo)?;
        drop(shared);
        agents::ring();
        Ok(true)
    }

    pub(super) fn structure_dirty(&self) -> bool {
        self.place
            .structure
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|s| s.current != s.saved)
    }

    pub(super) fn write_with_structure(
        &self,
        path: &Path,
        bytes: &[u8],
        expected: Option<Stamp>,
        same: bool,
        copy: bool,
    ) -> Result<Option<Stamp>, String> {
        let save = || {
            write_checked(path, bytes, expected)
                .map_err(|e| format!("Saving {}: {e}", path.display()))
        };
        if !self
            .path()
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("kicad_pcb"))
        {
            return save();
        }
        let mut shared = self.place.structure.lock().unwrap();
        if shared.is_none() && !same {
            *shared = Some(Construction::load(self.path())?);
        }
        let Some(s) = shared.as_mut() else {
            return save();
        };
        if same && s.current == s.saved {
            return save();
        }
        let file = companion(path);
        let stamp = Stamp::of(&file);
        let old = read(&file)?;
        if same && old != s.saved || !same && old.is_some() {
            return Err(format!("Saving {}: {CHANGED}", file.display()));
        }
        if old == s.current {
            return save();
        }
        let board = stage(path, bytes).map_err(|e| e.to_string())?;
        if expected.is_some() && Stamp::of(path) != expected {
            return Err(CHANGED.into());
        }
        let write = |data: &Bytes, guard: Option<Stamp>| match data {
            Some(data) if guard.is_none() => create_companion(&file, data),
            Some(data) => write_checked(&file, data, guard).map(drop),
            None if Stamp::of(&file) == guard => fs::remove_file(&file),
            None => Err(io::Error::other(CHANGED)),
        };
        write(&s.current, stamp).map_err(|e| format!("Saving {}: {e}", file.display()))?;
        match board.place(path, expected) {
            Ok(saved) => {
                if !copy {
                    s.saved = s.current.clone();
                }
                Ok(saved)
            }
            Err(e) => {
                let guard = Stamp::of(&file);
                if read(&file)? != s.current {
                    return Err(format!("{e}. Companion changed during rollback."));
                }
                write(&old, guard)
                    .map_err(|undo| format!("{e}. Restoring {}: {undo}", file.display()))?;
                Err(e.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn competing_creation_keeps_the_first_companion() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("board.backplane.json");
        create_companion(&file, b"first").unwrap();
        assert!(create_companion(&file, b"second").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"first");
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 1);
    }

    #[test]
    fn invalid_metadata_is_rejected() {
        for data in [
            "{",
            "[]",
            r#"{"format":"backplane-kicad-metadata","version":1,"items":{"root":[]}}"#,
        ] {
            assert!(metadata(&Some(data.as_bytes().into())).is_err());
        }
    }

    #[test]
    fn mixed_history_branches_together() {
        let mut board = steps::Steps::default();
        let mut s = Construction::default();
        board.edit(1);
        let first = board.last();
        s.change(&Value::Null, &json!({"schema_version":1}))
            .unwrap();
        let second = s.order.last();
        assert_ne!(first, second);
        assert_eq!(steps::due([&board, &s.order].into_iter(), false), second);
        s.replay(false).unwrap();
        assert_eq!(steps::due([&board, &s.order].into_iter(), false), first);
        board.replay(false, 1, 2);
        assert_eq!(steps::due([&board, &s.order].into_iter(), true), first);
        board.replay(true, 2, 3);
        assert_eq!(steps::due([&board, &s.order].into_iter(), true), second);
        board.edit(4);
        assert_eq!(steps::due([&board, &s.order].into_iter(), true), None);
    }

    #[test]
    #[ignore = "requires KICAD_REF and BACKPLANE_ECAD_LIB"]
    fn shared_structure_save_undo_and_conflict() {
        let src = PathBuf::from(std::env::var_os("KICAD_REF").unwrap())
            .join("demos/backplane-structure/rigid-flex-bridge.kicad_pcb");
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(src.file_name().unwrap());
        let file = companion(&path);
        fs::copy(&src, &path).unwrap();
        fs::copy(companion(&src), &file).unwrap();
        let original = fs::read(&file).unwrap();
        let mut one = Document::open_shared(&path).unwrap();
        let mut two = one.beside().unwrap();
        let before = one.board_structure().unwrap();
        let mut after = before.clone();
        after["regions"][0]["name"] = json!("Changed island");
        one.change_structure(&before, &after).unwrap();
        assert_eq!(two.board_structure().unwrap(), after);
        assert!(two.dirty());
        assert_eq!(fs::read(&file).unwrap(), original);
        two.undo().unwrap();
        assert_eq!(one.board_structure().unwrap(), before);
        assert!(!one.dirty());
        one.redo().unwrap();
        two.save().unwrap();
        assert_eq!(
            metadata(&read(&file).unwrap()).unwrap()["items"]["root"]["board_structure"],
            after
        );
        one.undo().unwrap();
        one.save().unwrap();
        assert_eq!(fs::read(&file).unwrap(), original);
        two.redo().unwrap();
        fs::write(&file, b"other writer").unwrap();
        assert!(two.save().is_err());
        assert_eq!(fs::read(&file).unwrap(), b"other writer");
        assert!(one.dirty());
    }
}
