//! From a part or net on the board to where it is in the schematic, and back.
use super::*;
use crate::editors::schematic_hierarchy::SymbolInstanceLocation;

/// How much is shown around what was gone to, at the least, in mm.
const ROOM: f64 = 60.;

/// What to go to in the other editor.
enum Target {
    Parts(Vec<String>),
    Net(String),
}

/// What is there with enough around them to see where they are.
fn around([x, y, r, b]: Rect) -> Rect {
    let grow = |a: f64, b: f64| ((ROOM - (b - a)) / 2.).max((b - a) * 0.25);
    let (w, h) = (grow(x, r), grow(y, b));
    [x - w, y - h, r + w, b + h]
}

/// The copy of a sheet to go to: the one on screen if any of the parts is on it, or else the first.
fn sheet_of(found: &[SymbolInstanceLocation], here: &str) -> Option<(PathBuf, String, Vec<String>)> {
    let first = found.iter().find(|l| l.instance_path == here).or(found.first())?;
    let on = found.iter().filter(|l| l.instance_path == first.instance_path);
    Some((first.sheet_file.clone(), first.instance_path.clone(), on.map(|l| l.symbol_uuid.clone()).collect()))
}

/// Whether `root` is the schematic of `board`: the one of the same name beside it, as in KiCad.
fn own_schematic(root: &Path, board: &Path) -> bool {
    is_file(root, &board.with_extension("kicad_sch"))
}

/// The sheet of a schematic that was open beside the board, the first sheet of that, and which copy it was.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Before {
    file: Option<PathBuf>,
    root: Option<PathBuf>,
    copy: String,
}

fn gone(net: &str) -> String {
    format!("The schematic has no net {}: the board is not up to date with it", crate::engine::net_shown(net))
}

impl Sheet {
    /// The references of the parts selected, also of those with only a pad or pin selected.
    fn chosen_parts(&mut self) -> Vec<String> {
        let ids = self.whole_parts();
        self.references(ids)
    }
    fn references(&mut self, ids: Vec<u64>) -> Vec<String> {
        let mut out = vec![];
        for id in ids {
            if !self.doc.kind(id).is_ok_and(|k| k.0 == "footprint" || k.0 == "symbol") {
                continue;
            }
            let name = self.doc.properties_now(id, false).ok().and_then(|p| p.into_iter().find(|f| f.0 == "Reference")).map(|f| f.1);
            if let Some(name) = name.filter(|n| !n.is_empty() && !n.starts_with('#') && !out.contains(n)) {
                out.push(name);
            }
        }
        out
    }
    fn chosen_net(&mut self) -> Option<String> {
        let ids: Vec<u64> = self.tools.selection.iter().copied().collect();
        let nets = ids.into_iter().filter_map(|id| self.doc.properties(id).ok()?.into_iter().find(|p| p.0 == "Net"));
        nets.map(|p| p.1).find(|n| !n.is_empty())
    }
    /// The net stands out, all of it in view. False when there is nothing of it here.
    pub(super) fn go_to_net(&mut self, net: &str) -> Result<bool, String> {
        if self.doc.net_items(net)?.is_empty() {
            return Ok(false);
        }
        let shown = self.highlight_mem.highlight_explicit(Some(net)).to_vec();
        self.highlight_many(&shown)?;
        if let Some(bounds) = self.scene.lit_bounds() {
            self.view.fit(around(bounds));
        }
        Ok(true)
    }
    pub(super) fn go_to(&mut self, parts: Vec<Address>) -> Result<(), String> {
        self.select(parts)?;
        self.scene.selected = self.tools.selection.iter().copied().collect();
        if let Some(bounds) = self.scene.selection_bounds() {
            self.view.fit(around(bounds));
        }
        Ok(())
    }
}

impl KicadBloodPane {
    pub(super) fn cross_probe(&mut self, cx: &mut Context<Self>) {
        self.forget_waiting();
        self.cross_probe_on(cx);
    }
    /// The same, also after it had to wait.
    pub(super) fn cross_probe_on(&mut self, cx: &mut Context<Self>) {
        let done = match self.mode() {
            EditorMode::Pcb => self.probe_schematic().map(|note| (EditorMode::Schematic, note)),
            EditorMode::Schematic => self.probe_board().map(|note| (EditorMode::Pcb, note)),
            _ => Err("Select a part on the board or in the schematic first".into()),
        };
        match done {
            Ok(_) if self.awaits_names() => {}
            Ok((mode, note)) => {
                self.enter(mode, cx);
                self.message = note;
            }
            Err(why) => self.message = Some(why),
        }
    }
    /// Both belong together when the schematic's first sheet has the board's name and folder.
    pub(super) fn same_project(&self) -> Result<(), String> {
        let board = self.sheets.get(&EditorMode::Pcb).ok_or("Open the board first")?.doc.path();
        let root = self.schematic_root_path().ok_or("Open the schematic first")?;
        if own_schematic(&root, board) { Ok(()) } else { Err(format!("{} belongs to another schematic", board.display())) }
    }
    /// The tree of the schematic `root`, at the sheet that is on screen if it is one of its own.
    fn show_project(&mut self, root: &Path) -> Result<(), String> {
        match self.hierarchy.show_project(root) {
            Followed::Here => {}
            Followed::Back => {
                let read = self.reread_tree();
                self.say(read);
            }
            Followed::Nowhere => self.hierarchy.load_root(root)?,
        }
        if let Some(shown) = self.sheets.get(&EditorMode::Schematic) {
            self.hierarchy.sync_open_file(shown.doc.path());
        }
        Ok(())
    }
    /// The parts selected, or else the net of what is selected, or else the net that stands out.
    fn chosen(&mut self, mode: EditorMode) -> Result<Target, String> {
        let sheet = self.sheets.get_mut(&mode).ok_or("Open a board or schematic first")?;
        let parts = sheet.chosen_parts();
        if !parts.is_empty() {
            return Ok(Target::Parts(parts));
        }
        let net = sheet.chosen_net().or_else(|| self.ui.layers.highlighted_net.clone().filter(|n| !n.is_empty()));
        net.map(Target::Net).ok_or_else(|| "Select a part or a wire first".into())
    }
    fn probe_board(&mut self) -> Result<Option<String>, String> {
        let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or("Open a board or schematic first")?;
        if !sheet.tools.selection.is_empty() && sheet.chosen_parts().is_empty() && self.after_names(live_probe::Later::CrossProbe) {
            return Ok(None);
        }
        let target = self.chosen(EditorMode::Schematic)?;
        self.bring_board()?;
        self.same_project()?;
        let board = self.sheets.get_mut(&EditorMode::Pcb).ok_or("Open the board first")?;
        let parts = match target {
            Target::Parts(parts) => parts,
            Target::Net(net) if board.go_to_net(&net)? => {
                self.ui.layers.highlighted_net = Some(net);
                return Ok(None);
            }
            Target::Net(net) => return Err(format!("Not on the board: {net}")),
        };
        let (on, off): (Vec<_>, Vec<_>) = parts.into_iter().partition(|p| board.doc.find(p).is_ok());
        let missing = (!off.is_empty()).then(|| format!("Not on the board, or there more than once: {}", off.join(", ")));
        if on.is_empty() {
            return Err(missing.unwrap_or_default());
        }
        board.go_to(on.into_iter().map(Address::Name).collect())?;
        Ok(missing)
    }
    fn probe_schematic(&mut self) -> Result<Option<String>, String> {
        let target = self.chosen(EditorMode::Pcb)?;
        // That of the board, whatever other schematic is on screen.
        let root = self.sheets.get(&EditorMode::Pcb).ok_or("Open the board first")?.doc.path().with_extension("kicad_sch");
        if !root.is_file() {
            return Err("This board has no schematic beside it".into());
        }
        let (went, before) = self.names.probed_from.take().unwrap_or_else(|| (false, self.before()));
        let done = self.show_project(&root).and_then(|()| self.probe_parts_or_net(target, went, &before));
        if done.is_err() {
            self.go_back(before);
        }
        done
    }
    fn before(&self) -> Before {
        Before {
            file: self.sheets.get(&EditorMode::Schematic).map(|s| s.doc.path().to_owned()),
            root: self.hierarchy.tree.as_ref().map(|t| t.root_file.clone()),
            copy: self.hierarchy.active_path.clone(),
        }
    }
    /// What was open beside the board is so again, as the same copy. The tree is that of the schematic on screen, also
    /// when two schematics share the sheet.
    fn go_back(&mut self, before: Before) {
        if let Some(file) = before.file.as_ref().filter(|f| self.before().file.as_ref() != Some(f)) {
            let back = self.activate_schematic_sync(file, Some(&before.copy));
            self.say(back);
        }
        match (before.root, self.before().file) {
            (Some(root), _) => _ = self.show_project(&root).and_then(|()| {
                if self.hierarchy.active_path != before.copy {
                    self.hierarchy.enter_sheet(&before.copy);
                }
                self.show_active_copy()
            }),
            (None, Some(now)) => self.follow_schematic(&now, None),
            (None, None) => {}
        }
    }
    /// A net of the board is not waited for any more. Someone who went to the schematic meanwhile stays where they are.
    pub(super) fn end_probe(&mut self) {
        if let Some((_, before)) = self.names.probed_from.take()
            && self.mode() == EditorMode::Pcb
        {
            self.go_back(before);
        }
    }
    fn probe_parts_or_net(&mut self, target: Target, went: bool, before: &Before) -> Result<Option<String>, String> {
        let parts = match target {
            Target::Parts(parts) => parts,
            Target::Net(net) => return self.probe_net(net, went, before).map(|()| None),
        };
        let tree = self.hierarchy.tree.as_ref().ok_or("This board has no schematic beside it")?;
        let found: Vec<_> = parts.iter().map(|p| (p, tree.resolve_reference(p))).collect();
        let nowhere: Vec<_> = found.iter().filter(|f| f.1.is_empty()).map(|f| f.0.as_str()).collect();
        let places: Vec<_> = found.iter().flat_map(|f| f.1.iter().cloned()).collect();
        let Some((file, copy, symbols)) = sheet_of(&places, &self.hierarchy.active_path) else {
            return Err(format!("Not in the saved schematic: {}", nowhere.join(", ")));
        };
        let elsewhere = found.iter().filter(|f| !f.1.is_empty() && !f.1.iter().any(|l| l.instance_path == copy)).map(|f| f.0.as_str());
        let elsewhere: Vec<_> = elsewhere.collect();
        let mut notes = vec![];
        if !nowhere.is_empty() {
            notes.push(format!("Not in the saved schematic: {}", nowhere.join(", ")));
        }
        if !elsewhere.is_empty() {
            notes.push(format!("On other sheets: {}", elsewhere.join(", ")));
        }
        self.activate_schematic_sync(&file, Some(&copy))?;
        let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or("Open the schematic first")?;
        sheet.go_to(symbols.into_iter().map(Address::Name).collect())?;
        Ok((!notes.is_empty()).then(|| notes.join(". ")))
    }
    /// A copy of the sheet that was on screen has the same items, with other nets. Another project can have the same
    /// sheet with the same ids, which only its place tells.
    pub(super) fn show_active_copy(&mut self) -> Result<(), String> {
        let copy = self.hierarchy.active_node().map(|n| n.file.clone()).zip(self.hierarchy.active_instance());
        let place = self.hierarchy.tree.as_ref().and_then(|t| super::sheet_pages::place(t, &self.hierarchy.active_path));
        if let (Some(sheet), Some((file, (project, path)))) = (self.sheets.get_mut(&EditorMode::Schematic), copy)
            && is_file(&file, sheet.doc.path())
        {
            let other = sheet.doc.show_copy(&project, &path)?;
            if place.map(|p| sheet.doc.show_place(p)).transpose()?.unwrap_or(false) || other {
                sheet.refresh()?;
            }
        }
        Ok(())
    }
    /// The sheet on screen if the net is on it, or else the one with most of it. Nothing is opened before it is known
    /// which. `went` when that is open already and only its names were waited for.
    fn probe_net(&mut self, net: String, went: bool, before: &Before) -> Result<(), String> {
        use live_probe::Later::CrossProbe;
        self.show_active_copy()?;
        // Another schematic may have a net of that name, too.
        let tree = self.hierarchy.tree.as_ref();
        let ours = self.sheets.get(&EditorMode::Schematic).is_some_and(|s| tree.is_some_and(|t| !t.find_by_file(s.doc.path()).is_empty()));
        if ours && self.after_names(CrossProbe) {
            self.names.probed_from = Some((went, before.clone()));
            return Ok(());
        }
        let own = self.sheets.get_mut(&EditorMode::Schematic).filter(|_| ours);
        let here = own.map(|s| s.go_to_net(&net)).transpose()?;
        if here != Some(true) {
            if went {
                return self.go_to_listed(net);
            }
            if self.after_net_list(CrossProbe) {
                self.names.probed_from = Some((false, before.clone()));
                return Ok(());
            }
            let (file, copy) = self.sheet_with(&net).ok_or_else(|| gone(&net))?;
            self.activate_schematic_sync(&file, Some(&copy))?;
            self.show_active_copy()?;
            if self.after_names(CrossProbe) {
                self.names.probed_from = Some((true, before.clone()));
                return Ok(());
            }
            let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or("Open the schematic first")?;
            if !sheet.go_to_net(&net)? {
                return self.go_to_listed(net);
            }
        }
        self.ui.layers.highlighted_net = Some(net);
        Ok(())
    }
    /// A pin that nothing is connected to has a net, too, and no wire that could stand out.
    fn go_to_listed(&mut self, net: String) -> Result<(), String> {
        let on = self.listed_on(&net, &self.hierarchy.active_path);
        if on.is_empty() {
            return Err(gone(&net));
        }
        let sheet = self.sheets.get_mut(&EditorMode::Schematic).ok_or("Open the schematic first")?;
        sheet.highlight(None)?;
        sheet.go_to(on.into_iter().map(Address::Name).collect())?;
        self.ui.layers.highlighted_net = Some(net);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{SymbolInstanceLocation, around, own_schematic, sheet_of};

    #[test]
    fn a_board_goes_with_the_schematic_of_its_name() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        for name in ["a.kicad_sch", "a.kicad_pro", "sub.kicad_sch"] {
            std::fs::write(at(name), "").unwrap();
        }
        assert!(own_schematic(&at("a.kicad_sch"), &at("a.kicad_pcb")));
        assert!(!own_schematic(&at("sub.kicad_sch"), &at("a.kicad_pcb")));
        // The only project of the folder is still not that of a board with another name.
        assert!(!own_schematic(&at("a.kicad_sch"), &at("orphan.kicad_pcb")));
    }

    #[test]
    fn a_small_part_keeps_room_and_a_large_one_grows() {
        assert_eq!(around([10., 10., 12., 11.]), [-19., -19.5, 41., 40.5]);
        assert_eq!(around([0., 0., 200., 100.]), [-50., -25., 250., 125.]);
    }
    #[test]
    fn the_copy_on_screen_is_preferred() {
        let at = |copy: &str, id: &str| SymbolInstanceLocation {
            reference: "U1".into(),
            symbol_uuid: id.into(),
            sheet_file: "a.kicad_sch".into(),
            instance_path: copy.into(),
            sheet_name: String::new(),
            unit: 1,
        };
        let all = [at("/1", "a"), at("/2", "b"), at("/2", "c")];
        assert_eq!(sheet_of(&all, "/2").unwrap().2, ["b", "c"]);
        assert_eq!(sheet_of(&all, "/9").unwrap().1, "/1");
        assert!(sheet_of(&[], "/").is_none());
    }
}
