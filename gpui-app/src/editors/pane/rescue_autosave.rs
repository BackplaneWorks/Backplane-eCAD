//! KiCad's Rescue: takes back the last state that was kept automatically and never saved. KiCad names the action and
//! has nothing behind it, so this does what its tooltip says. What it replaces stays in the project's local history.
use super::local_history::{ago, history_of, keep_unsaved, now, repo::Settings, settings};
use super::*;

/// A state of a document that is newer than its last save.
#[derive(Debug, PartialEq)]
pub(super) struct Rescue {
    text: String,
    at: i64,
}
impl Rescue {
    pub fn says(&self, file: &Path) -> String {
        let name = file.file_name().unwrap_or_default().to_string_lossy();
        format!("{name} has an autosave from {} that was never saved. Rescue Autosave takes it back", ago(self.at, now()))
    }
}
/// When the file was last written, in seconds. A command or an API client saves without a version in the history, and
/// what it wrote is not to be replaced by an autosave from before it (as in KiCad 17.5).
fn written(file: &Path) -> Option<i64> {
    let time = std::fs::metadata(file).and_then(|m| m.modified()).ok()?;
    Some(time.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64)
}
/// The last autosave of `file`, if it is newer than the last save and not the same.
pub(super) fn newer(file: &Path, settings: &Settings) -> Result<Option<Rescue>, String> {
    let Some((history, project)) = history_of(file, settings) else { return Ok(None) };
    let disk = std::fs::read(file).unwrap_or_default();
    if settings.archives {
        let kept = project.autosave(file, settings, crate::engine::kicad_settings().as_deref());
        let Some(kept) = kept.filter(|k| k.is_file()) else { return Ok(None) };
        let time = |f: &Path| std::fs::metadata(f).and_then(|m| m.modified()).ok();
        let text = std::fs::read(&kept).map_err(|e| format!("{}: {e}", kept.display()))?;
        if text == disk || time(&kept) < time(file) {
            return Ok(None);
        }
        let at = time(&kept).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        return Ok(Some(Rescue { text: String::from_utf8_lossy(&text).into_owned(), at }));
    }
    let (Some(name), Some(kind)) = (project.name(file), file.extension().and_then(|e| e.to_str()?.strip_prefix("kicad_"))) else { return Ok(None) };
    let saved = history.last_save(kind);
    for s in history.snapshots()? {
        if Some(s.id) == saved {
            break;
        }
        // A save of the other kind of document may be on top of it.
        let Some(text) = history.file(s.id, &name)? else { continue };
        let before = saved.map(|id| history.file(id, &name)).transpose()?.flatten();
        // The file is still what was last saved, or something else wrote it: then the newer of the two counts.
        let other = before.as_ref() != Some(&disk);
        if text == disk || before.as_ref() == Some(&text) || (other && written(file) >= Some(s.at)) {
            return Ok(None);
        }
        return Ok(Some(Rescue { text: String::from_utf8_lossy(&text).into_owned(), at: s.at }));
    }
    Ok(None)
}
/// Puts it in the place of the file. What was there, and what was open, are versions before it.
fn take_back(file: &Path, open: Option<String>, rescue: &Rescue, settings: &Settings) -> Result<(), String> {
    let disk = std::fs::read_to_string(file).ok();
    if settings.archives {
        // There is one place for a state that is not saved, and now that is this one.
        crate::engine::persist(file, rescue.text.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))?;
        return disk.map_or(Ok(()), |text| keep_unsaved(file, open.unwrap_or(text), settings));
    }
    for text in disk.into_iter().chain(open).chain([rescue.text.clone()]) {
        keep_unsaved(file, text, settings)?;
    }
    crate::engine::persist(file, rescue.text.as_bytes()).map_err(|e| format!("{}: {e}", file.display()))
}

impl KicadBloodPane {
    pub(super) fn rescue_autosave(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<(), String> {
        if !matches!(self.mode(), EditorMode::Pcb | EditorMode::Schematic) {
            return Err("Rescue is for a board or a schematic".into());
        }
        self.settle_saves()?;
        let file = self.sheet()?.doc.path().to_owned();
        self.free_to_rescue(&file, cx)?;
        let settings = settings();
        if !settings.on {
            return Err("Backups are off in KiCad's preferences, so nothing is saved automatically".into());
        }
        let name = file.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let Some(rescue) = newer(&file, &settings)? else {
            return Err(format!("{name} has no autosave that is newer than its last save"));
        };
        let unsaved = self.sheet()?.doc.unsaved_now();
        let mark = self.sheet()?.doc.mark();
        let kept = if settings.archives { "The file as it is now becomes the autosave." } else { "The file as it is now stays in the project's local history, and so does what is open." };
        let answer = window.prompt(gpui::PromptLevel::Warning, &format!("Go back to the autosave of {name} from {}?", ago(rescue.at, now())), Some(&format!("It replaces the file and what is open. {kept}")), &["Rescue", "Cancel"], cx);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await.unwrap_or(1) != 0 {
                return;
            }
            let _ = this.update_in(cx, |this, _, cx| {
                let done = this.rescue_agreed(&file, unsaved, mark, &rescue, &settings, cx);
                match done {
                    Ok(()) => this.message = Some(format!("{name} is as it was {}", ago(rescue.at, now()))),
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
    pub(super) fn rescue_agreed(&mut self, file: &Path, unsaved: bool, mark: crate::engine::Mark, rescue: &Rescue, settings: &Settings, cx: &mut Context<Self>) -> Result<(), String> {
        self.settle_saves()?;
        self.free_to_rescue(file, cx)?;
        let _turn = crate::engine::person_turn();
        let sheet = self.sheet()?;
        if sheet.doc.path() != file || sheet.doc.mark() != mark {
            return Err("The document has changed meanwhile, so nothing was replaced".into());
        }
        let open = if unsaved { Some(sheet.doc.text()?) } else { None };
        take_back(file, open, rescue, settings)?;
        self.read_back(file.to_owned(), cx);
        Ok(())
    }
    fn free_to_rescue(&mut self, file: &Path, cx: &App) -> Result<(), String> {
        let handle = self.sheet()?.doc.handle();
        if self.held() || self.sheet()?.tools.busy() || self.held_elsewhere(cx).contains(&handle) {
            return Err(format!("Finish or close what is open over {} first, in every pane", file.display()));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn aged(file: &Path, by: u64) {
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(by);
        std::fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
    }
    fn project(text: &str) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.kicad_pro"), "{}").unwrap();
        let file = dir.path().join("a.kicad_pcb");
        std::fs::write(&file, text).unwrap();
        (dir, file)
    }
    #[test]
    fn the_last_state_that_was_not_saved_comes_back_and_the_rest_is_kept() {
        for archives in [false, true] {
            let settings = Settings { archives, ..Default::default() };
            let (_dir, file) = project("saved");
            aged(&file, 60);
            assert_eq!(newer(&file, &settings).unwrap(), None);
            keep_unsaved(&file, "saved".into(), &settings).unwrap();
            assert_eq!(newer(&file, &settings).unwrap(), None, "the same as the file");
            keep_unsaved(&file, "older".into(), &settings).unwrap();
            keep_unsaved(&file, "lost".into(), &settings).unwrap();
            let rescue = newer(&file, &settings).unwrap().unwrap();
            assert_eq!(rescue.text, "lost");
            assert!(rescue.says(&file).contains("a.kicad_pcb has an autosave from just now"));
            take_back(&file, Some("open".into()), &rescue, &settings).unwrap();
            assert_eq!(std::fs::read_to_string(&file).unwrap(), "lost");
            if archives {
                assert_eq!(newer(&file, &settings).unwrap().map(|r| r.text).as_deref(), Some("open"));
                continue;
            }
            assert_eq!(newer(&file, &settings).unwrap(), None);
            let (history, _) = history_of(&file, &settings).unwrap();
            let texts: Vec<String> = history.versions(".kicad_pcb", "a.kicad_pcb").unwrap().iter().map(|s| String::from_utf8(history.file(s.id, "a.kicad_pcb").unwrap().unwrap()).unwrap()).collect();
            assert_eq!(texts, ["lost", "open", "saved", "lost", "older"]);
        }
    }
    #[test]
    fn a_file_written_after_the_autosave_is_not_replaced() {
        for archives in [false, true] {
            let settings = Settings { archives, ..Default::default() };
            let (_dir, file) = project("saved");
            aged(&file, 60);
            keep_unsaved(&file, "saved".into(), &settings).unwrap();
            keep_unsaved(&file, "autosaved".into(), &settings).unwrap();
            std::fs::write(&file, "saved by a command").unwrap();
            assert_eq!(newer(&file, &settings).unwrap(), None);
            aged(&file, 60);
            assert_eq!(newer(&file, &settings).unwrap().map(|r| r.text).as_deref(), Some("autosaved"));
        }
    }
}
