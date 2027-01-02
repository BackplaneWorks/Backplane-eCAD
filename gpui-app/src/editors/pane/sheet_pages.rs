//! The page number of a sheet, and the sheet tree kept in step with what is not saved yet.
use super::schematic_hierarchy::{HierarchyTree, SheetNode, stub_of, with_page};
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::{Place, TextMark};
use crate::engine::agents::{attached_doc_key, canonical_path, exact_doc_key};

/// The sheet block with this id.
fn block(root: &Sexpr, uuid: &str) -> Option<Sexpr> {
    root.all("sheet").find(|s| s.get("uuid").is_some_and(|u| u.arg(0) == uuid)).cloned()
}

/// The page list of the top sheet with this page for itself. Others that old files have there stay.
fn top_page(root: &Sexpr, page: &str) -> Sexpr {
    let own = sexpr::list("path", [sexpr::quote("/"), sexpr::list("page", [sexpr::quote(page)])]);
    let mut all = root.get("sheet_instances").cloned().unwrap_or_else(|| sexpr::list("sheet_instances", []));
    match all.items_mut().iter_mut().find(|n| n.key() == "path" && n.arg(0) == "/") {
        Some(old) => *old = own,
        None => all.items_mut().push(own),
    }
    all
}

/// What a page can be called: anything in one line that no other sheet has.
fn allowed(tree: &HierarchyTree, instance: &str, page: &str) -> Result<(), String> {
    if page.is_empty() || page.chars().any(char::is_control) {
        return Err("A page needs a number or a short name".into());
    }
    match tree.nodes.iter().find(|n| n.instance_path != instance && !n.looped && n.page == page) {
        Some(n) => Err(format!("Page {page} is {} already", n.name)),
        None => Ok(()),
    }
}

/// What the texts of a copy of a sheet can say about where it is.
pub(super) fn place(tree: &HierarchyTree, instance: &str) -> Option<Place> {
    let node = tree.find_by_path(instance)?;
    let page = |n: &SheetNode| n.printed_page().to_owned();
    Some(Place {
        page: page(node),
        count: tree.count().to_string(),
        name: node.variable_name.clone(),
        file: node.variable_file.clone(),
        projectless: tree.projectless,
        project_file: Some(tree.root_file.with_extension("kicad_pro")),
        path: tree.name_path(instance),
        inner: tree.children_of(instance).into_iter().map(|n| (n.sheet_uuid.clone(), page(n), n.variable_name.clone(), n.variable_file.clone())).collect(),
        copies: tree.copies_of(node),
    })
}

impl KicadBloodPane {
    /// Asks for the page of a sheet: this one, the one selected, or the one on screen.
    pub(super) fn ask_page(&mut self, instance: Option<String>) -> Result<(), String> {
        let mut selected = || -> Option<String> {
            let sheet = self.sheets.get_mut(&EditorMode::Schematic)?;
            let &[id] = &sheet.whole_selection()[..] else { return None };
            (sheet.doc.kind(id).ok()?.0 == "sheet").then(|| sheet.doc.uuid(id).ok())?
        };
        let instance = match (instance, selected()) {
            (Some(path), _) => path,
            (None, Some(uuid)) => format!("{}/{uuid}", self.hierarchy.active_path.trim_end_matches('/')),
            _ => self.hierarchy.active_path.clone(),
        };
        let tree = self.hierarchy.tree.as_ref().ok_or("Open a schematic first")?;
        let node = tree.find_by_path(&instance).ok_or("That sheet is not in the schematic")?;
        let (name, page) = (node.name.clone(), node.page.clone());
        self.ask(Ask::SheetPage { instance, name }, page);
        Ok(())
    }
    pub(super) fn set_page(&mut self, instance: &str, page: &str) -> Result<(), String> {
        let page = page.trim();
        let tree = self.hierarchy.tree.as_ref().ok_or("Open a schematic first")?;
        let node = tree.find_by_path(instance).ok_or("That sheet is not in the schematic")?;
        allowed(tree, instance, page)?;
        if node.page == page {
            return Ok(());
        }
        let (uuid, name) = (node.sheet_uuid.clone(), node.name.clone());
        if node.depth == 0 {
            self.on_sheets(&[node.file.clone()], |_, doc| {
                let root = sexpr::parse(&doc.text()?).map_err(|e| e.to_string())?;
                doc.put_sections("Sheet page number", &[top_page(&root, page)])
            })?;
            return self.show_page(&name, page);
        }
        let parent = tree.parent_of(instance).ok_or("The top sheet is in no other")?;
        let (file, path) = (parent.file.clone(), tree.kicad_instance_path(parent));
        let project = tree.root_file.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        self.on_sheets(std::slice::from_ref(&file), |_, doc| {
            let root = sexpr::parse(&doc.text()?).map_err(|e| e.to_string())?;
            let sheet = block(&root, &uuid).ok_or("The sheet is gone")?;
            doc.rewrite("Sheet page number", &[with_page(&sheet, &project, &path, page)])
        })?;
        self.show_page(&name, page)
    }
    fn show_page(&mut self, name: &str, page: &str) -> Result<(), String> {
        self.reread_tree()?;
        self.message = Some(format!("{name} is page {page}"));
        self.sync();
        Ok(())
    }
    /// Asks for the name of a new top-level sheet in this project.
    pub(super) fn ask_top_sheet(&mut self) -> Result<(), String> {
        self.schematic_only()?;
        self.hierarchy.tree.as_ref().ok_or("Open a schematic first")?;
        self.ask(Ask::TopSheetName, "");
        Ok(())
    }
    /// Asks for the filename of a new top-level sheet after its name was entered.
    pub(super) fn ask_top_sheet_file(&mut self, name: String) {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().any(char::is_control) {
            self.say(Err("Top-level sheet name cannot be empty.".into()));
            return;
        }
        let safe = |c: char| if c.is_whitespace() || c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c };
        let file = format!("{}.kicad_sch", name.chars().map(safe).collect::<String>());
        self.ask(Ask::TopSheetFile { name }, file);
    }
    /// Creates a new top-level schematic sheet in the current project's `.kicad_pro`
    /// (`schematic.top_level_sheets`) and refreshes the hierarchy tree.
    pub(super) fn add_top_sheet(&mut self, name: &str, filename: &str) -> Result<PathBuf, String> {
        let root = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone()).ok_or("Open a schematic first")?;
        let project_file = root.with_extension("kicad_pro");
        let created = create_top_sheet(&project_file, name, filename)?;
        self.reread_tree()?;
        self.message = Some(format!("Added top-level sheet {name}"));
        self.sync();
        Ok(created)
    }
    /// The tree of the sheets as they are now, saved or not, also where an agent changed one that nobody has open.
    /// When one of them cannot be read the tree stays as it was.
    pub(super) fn reread_tree(&mut self) -> Result<(), String> {
        let Some(root) = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone()) else { return Ok(()) };
        let _turn = crate::engine::person_turn();
        let _ = self.see_apart();
        let apart = self.apart.1.clone();
        let mut open: Vec<&mut Sheet> = self.open_schematics().collect();
        // As the engine names them: from the root's real folder, with links below it left as they are. A link is
        // another document there than the file it leads to, which can be open here.
        let real = canonical_path(&root).unwrap_or_else(|_| root.clone());
        let dirs = root.parent().zip(real.parent());
        let key = |file: &Path| {
            let below = dirs.and_then(|(shown, real)| Some(real.join(file.strip_prefix(shown).ok()?)));
            exact_doc_key(below.as_deref().unwrap_or(file))
        };
        let mut failed = None;
        let tree = HierarchyTree::read(&root, &mut |file| {
            let id = key(file);
            let changed = apart.iter().find(|f| exact_doc_key(f) == id);
            // An open sheet by the name it was given to the engine under, which is never that of a link.
            let at = open.iter().position(|s| attached_doc_key(s.doc.handle(), s.doc.path()) == id);
            let at = at.or_else(|| if changed.is_some() { None } else { open.iter().position(|s| is_file(file, s.doc.path())) });
            // Before the text, so that what changes meanwhile is read again.
            let mark = match at {
                Some(at) => {
                    let doc = &mut open[at].doc;
                    (doc.behind() == Ok(false)).then(|| TextMark::Open(doc.handle(), doc.revision()))
                }
                None if changed.is_some() => None,
                None => crate::engine::text_mark(file),
            };
            if at.is_none() && changed.is_none() && !file.exists() {
                return Err(format!("{} is missing", file.display()));
            }
            let read = stub_of(file.to_owned(), mark, || match (at, changed) {
                (Some(at), _) => open[at].doc.text(),
                (None, Some(sheet)) => crate::engine::agents::engine_text(sheet),
                (None, None) => crate::engine::text_of(file),
            });
            // The tree itself only leaves out what is below such a sheet.
            read.inspect_err(|e| failed = failed.take().or(Some(e.clone())))
        })?;
        if let Some(why) = failed {
            return Err(why);
        }
        self.hierarchy.tree = Some(tree);
        if let Some(file) = self.sheets.get(&EditorMode::Schematic).map(|s| s.doc.path().to_owned()) {
            self.hierarchy.sync_open_file(&file);
        }
        Ok(())
    }
    /// Reads the tree again when a sheet in the open file came, went or changed, and keeps
    /// in-memory symbol/wire counts current for all open schematics before save.
    pub(super) fn follow_sheets(&mut self) {
        let Some(sheet) = self.sheets.get(&EditorMode::Schematic) else { return };
        let now = Some((sheet.doc.path().to_owned(), sheet.doc.sheets_mark()));
        if self.seen_sheets != now {
            let edited = self.seen_sheets.as_ref().map(|s| &s.0) == now.as_ref().map(|s| &s.0);
            self.seen_sheets = now;
            if edited {
                let read = self.reread_tree();
                self.say(read);
                // The trees of the other panes follow.
                self.group.sheets.set(self.group.sheets.get() + 1);
                self.seen_tree = self.group.sheets.get();
            }
        }
        let counts: Vec<(PathBuf, usize, usize)> = self
            .open_schematics()
            .into_iter()
            .map(|s| {
                let (symbols, wires) = s.doc.symbol_and_wire_counts();
                (s.doc.path().to_owned(), symbols, wires)
            })
            .collect();
        if let Some(tree) = self.hierarchy.tree.as_mut() {
            for (path, symbols, wires) in counts {
                tree.update_counts(&path, symbols, wires);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HierarchyTree, allowed, place};
    use crate::editors::sexpr::parse;
    use std::path::Path;

    /// The tree of KICAD_PROBE_ROOT, a large project, is read again: all of it, then only what changed.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display, Blood runtime and KICAD_PROBE_ROOT"]
    fn only_changed_files_are_read_for_the_tree() {
        use crate::editors::pane::*;
        use crate::editors::schematic_hierarchy::{READ, STUBS};
        let from = std::path::PathBuf::from(std::env::var_os("KICAD_PROBE_ROOT").unwrap()).canonicalize().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        for file in from.parent().unwrap().read_dir().unwrap().flatten().map(|f| f.path()) {
            if file.extension().is_some_and(|e| e == "kicad_sch" || e == "kicad_pro") {
                std::fs::copy(&file, dir.join(file.file_name().unwrap())).unwrap();
            }
        }
        let root = dir.join(from.file_name().unwrap());
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            let window = cx.open_window(WindowOptions::default(), |window, cx| {
                cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(root.clone()), socket: None, timings: false }, window, cx))
            }).unwrap();
            cx.spawn(async move |cx| {
                const S: EditorMode = EditorMode::Schematic;
                let pane = window.update(cx, |_, _, cx| cx.entity()).unwrap();
                while !pane.update(cx, |p, _| p.sheets.contains_key(&S) && p.hierarchy.tree.is_some() && !p.reading && !p.behind).unwrap() {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
                pane.update(cx, |p, cx| {
                    // The first change to a sheet: opening the project has read the others.
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let ids: Vec<u64> = sheet.doc.scene().unwrap().items().iter().map(|i| i.id).collect();
                    let id = ids.into_iter().find(|id| sheet.doc.kind(*id).is_ok_and(|k| k.0 == "sheet")).unwrap();
                    let before = READ.get();
                    p.apply(&[Edit::Move { ids: vec![id], delta: [1.27, 0.] }]).unwrap();
                    let began = Instant::now();
                    p.sync();
                    println!("TREE first change: {} files, sync {:?}", READ.get() - before, began.elapsed());
                    assert_eq!(READ.get() - before, 1);
                    let mut again = |p: &mut KicadBloodPane, what: &str| {
                        let (before, began) = (READ.get(), Instant::now());
                        p.reread_tree().unwrap();
                        let read = READ.get() - before;
                        println!("TREE {what}: {read} files in {:?}", began.elapsed());
                        read
                    };
                    let shown = |p: &KicadBloodPane| {
                        let tree = p.hierarchy.tree.as_ref().unwrap();
                        tree.nodes.iter().map(|n| (n.instance_path.clone(), n.name.clone(), n.page.clone(), n.file.clone(), n.symbol_count, n.wire_count, n.pins.len())).collect::<Vec<_>>()
                    };
                    STUBS.with_borrow_mut(|all| all.clear());
                    assert!(again(p, "all") > 10);
                    let tree = shown(p);
                    assert_eq!(again(p, "nothing changed"), 0);
                    assert_eq!(shown(p), tree);
                    // As it is read from the files alone.
                    let disk = |f: &Path| parse(&std::fs::read_to_string(f).unwrap()).map_err(|e| e.to_string());
                    p.hierarchy.tree = Some(HierarchyTree::read(&root, &mut |f| disk(f)).unwrap());
                    assert_eq!(shown(p), tree);
                    // One that is not open is written by another program.
                    let child = p.hierarchy.tree.as_ref().unwrap().nodes.iter().find(|n| n.file != root && n.wire_count > 0).unwrap().file.clone();
                    let text = std::fs::read_to_string(&child).unwrap();
                    std::fs::write(&child, text.replacen("(wire", "(wire (pts (xy 1 1) (xy 2 1))) (wire", 1)).unwrap();
                    assert_eq!(again(p, "one written"), 1);
                    let count = |tree: &[(String, String, String, PathBuf, usize, usize, usize)]| tree.iter().find(|n| n.3 == child).unwrap().5;
                    assert_eq!(count(&shown(p)), count(&tree) + 1);
                    // A sheet symbol is moved in the open one.
                    let sheet = p.sheets.get_mut(&S).unwrap();
                    let ids: Vec<u64> = sheet.doc.scene().unwrap().items().iter().map(|i| i.id).collect();
                    let id = ids.into_iter().find(|id| sheet.doc.kind(*id).is_ok_and(|k| k.0 == "sheet")).unwrap();
                    let before = READ.get();
                    p.apply(&[Edit::Move { ids: vec![id], delta: [1.27, 0.] }]).unwrap();
                    let began = Instant::now();
                    p.sync();
                    println!("TREE sheet symbol moved: {} files, sync {:?}", READ.get() - before, began.elapsed());
                    assert_eq!(READ.get() - before, 1);
                    cx.notify();
                }).unwrap();
                ended.set(true);
                cx.update(|cx| cx.quit()).unwrap();
            }).detach();
        });
        assert!(done.get(), "the check did not finish");
    }

    /// Root is shown and Leaf, below Mid, is parked. An agent takes Leaf out of Mid, which nobody has open, or
    /// which is parked too.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires isolated X display and Blood runtime"]
    fn the_tree_follows_sheets_that_are_not_shown() {
        use crate::editors::pane::*;
        use crate::engine::agents::{self, field};
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().canonicalize().unwrap();
        let at = |name: &str| dir.join(name).with_extension("kicad_sch");
        let u = |n: u32| format!("50000000-0000-4000-8000-{n:012}");
        let small = "(effects (font (size 1.27 1.27)))";
        let sheet = |id: u32, file: &str, path: String| format!(r#"(sheet (at {id} 50) (size 1 1) (exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no) (stroke (width 0) (type solid)) (fill (color 0 0 0 0)) (uuid "{}")
            (property "Sheetname" "s{id}" (at 50 49 0) {small}) (property "Sheetfile" "{file}.kicad_sch" (at 50 71 0) {small}) (instances (project "root" (path "{path}" (page "{id}")))))"#, u(id));
        let below = |id: u32| format!("/{}/{}", u(1), u(id));
        for (id, name, body) in [
            (1, "root", format!("{} {}", sheet(11, "mid", format!("/{}", u(1))), sheet(12, "other", format!("/{}", u(1)))) + &sheet(15, "alias", format!("/{}", u(1))) + &sheet(17, "link", format!("/{}", u(1)))),
            (6, "real", sheet(16, "bud", below(15))),
            (7, "bud", String::new()),
            (8, "far", sheet(18, "tip", below(17))),
            (9, "tip", String::new()),
            (2, "mid", sheet(13, "leaf", below(11))),
            (3, "other", sheet(14, "twig", below(12))),
            (4, "leaf", String::new()),
            (5, "twig", String::new()),
        ] {
            std::fs::write(at(name), format!(r#"(kicad_sch (version 20260306) (generator "eeschema") (generator_version "10.0") (uuid "{}") (paper "A4") (lib_symbols) {body} (embedded_fonts no))"#, u(id))).unwrap();
        }
        std::fs::write(dir.join("root.kicad_pro"), "{}").unwrap();
        std::os::unix::fs::symlink("real.kicad_sch", at("alias")).unwrap();
        std::os::unix::fs::symlink("far.kicad_sch", at("link")).unwrap();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let ended = done.clone();
        Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
            cx.open_window(WindowOptions::default(), |window, cx| {
                let options = Options { started: Instant::now(), path: Some(dir.join("root.kicad_sch")), socket: None, timings: false };
                let host = cx.new(|cx| KicadBloodPane::new(options, window, cx));
                let pane = host.clone();
                cx.spawn(async move |cx| {
                    for _ in 0..200 {
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                        if pane.update(cx, |p, _| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).unwrap() {
                            break;
                        }
                    }
                    pane.update(cx, |p, _| {
                        let at = |name: &str| dir.join(name).with_extension("kicad_sch");
                        for name in ["leaf", "twig", "other", "bud", "real", "tip", "link", "root"] {
                            p.activate_schematic_sync(&at(name), None).unwrap();
                        }
                        let delete = |file: &str, id: u32| {
                            let project = [field(1, b"root"), field(2, dir.to_str().unwrap().as_bytes())].concat();
                            let document = [vec![8, 1], field(3, &field(2, file.as_bytes())), field(5, &project)].concat();
                            let body = [field(1, &field(1, &document)), field(2, &field(1, u(id).as_bytes()))].concat();
                            let command = [field(1, b"type.googleapis.com/kiapi.common.commands.DeleteItems"), field(2, &body)].concat();
                            let request = [field(1, &field(2, b"agent:test")), field(2, &command)].concat();
                            agents::answer(&request, Duration::from_secs(5)).unwrap();
                        };
                        let has = |p: &KicadBloodPane| ["mid", "leaf", "other", "twig"].map(|f| super::super::tabs::on_screen(&p.hierarchy, &at(f)));
                        p.reread_tree().unwrap();
                        assert_eq!(has(p), [true; 4]);
                        delete("mid.kicad_sch", 13);
                        assert_eq!(crate::engine::unsaved_apart().unwrap(), [at("mid")]);
                        p.reread_tree().unwrap();
                        assert_eq!(has(p), [true, false, true, true]);
                        delete("other.kicad_sch", 14);
                        p.reread_tree().unwrap();
                        assert_eq!(has(p), [true, false, true, false]);
                        // A link is a document of its own, also while the file it leads to is open, by either name.
                        let shows = |p: &KicadBloodPane, f: &str| super::super::tabs::on_screen(&p.hierarchy, &at(f));
                        for (link, id, below) in [("alias", 16, "bud"), ("link", 18, "tip")] {
                            assert!(shows(p, below));
                            delete(&format!("{link}.kicad_sch"), id);
                            assert!(crate::engine::unsaved_apart().unwrap().contains(&at(link)));
                            p.reread_tree().unwrap();
                            assert!(!shows(p, below), "{link}");
                        }
                        // One that cannot be read leaves the tree as it is.
                        std::fs::write(at("mid"), "(").unwrap();
                        crate::engine::agents::discard_lazy_sheet(&at("root"), &at("mid")).unwrap();
                        assert!(p.reread_tree().is_err());
                        assert_eq!(has(p), [true, false, true, false]);
                    }).unwrap();
                    ended.set(true);
                    cx.update(|cx| cx.quit()).unwrap();
                }).detach();
                host
            }).unwrap();
        });
        assert!(done.get(), "the check did not finish");
    }
    #[test]
    fn a_page_belongs_to_one_sheet() {
        let sheet = |id: &str, page: &str| format!(r#"(sheet (uuid "{id}") (property "Sheetname" "N{id}") (instances (project "t" (path "/r" (page "{page}")))))"#);
        let text = format!(r#"(kicad_sch (uuid "r") {} {})"#, sheet("a", "2"), sheet("b", "A3"));
        let tree = HierarchyTree::read(Path::new("/none/t.kicad_sch"), &mut |_| Ok(parse(&text).unwrap())).unwrap();
        assert!(allowed(&tree, "/a", "2").is_ok() && allowed(&tree, "/a", "B").is_ok());
        assert_eq!(allowed(&tree, "/a", "A3").unwrap_err(), "Page A3 is Nb already");
        assert!(allowed(&tree, "/a", "").is_err() && allowed(&tree, "/a", "1").is_err());
        let there = place(&tree, "/b").unwrap();
        assert_eq!([there.page, there.count, there.name, there.path], ["A3", "3", "Nb", "/Nb/"]);
        let root = place(&tree, "/").unwrap();
        assert!(root.projectless);
        assert_eq!(root.name, "Root");
        assert!(root.file.ends_with("t.kicad_sch"));
        assert_eq!(root.inner.len(), 2);
    }

    #[test]
    fn the_top_page_leaves_the_others() {
        let says = |text: &str| super::top_page(&parse(text).unwrap(), "C").compact();
        let old = says(r#"(kicad_sch (sheet_instances (path "/" (page "1")) (path "/a/" (page "2"))))"#);
        assert_eq!(old, r#"(sheet_instances (path "/" (page "C")) (path "/a/" (page "2")))"#);
        assert_eq!(says("(kicad_sch)"), r#"(sheet_instances (path "/" (page "C")))"#);
    }

    /// Prints the texts of every sheet of KICAD_TEST_FILE that say where they are.
    #[test]
    #[ignore = "KICAD_TEST_FILE"]
    fn places_as_shown() {
        use crate::{canvas::Shape, engine::Document};
        let tree = HierarchyTree::from_root(std::env::var_os("KICAD_TEST_FILE").unwrap().as_ref()).unwrap();
        for n in &tree.nodes {
            let mut doc = Document::open(&n.file).unwrap();
            doc.show_copy("P", &tree.kicad_instance_path(n)).unwrap();
            doc.show_place(place(&tree, &n.instance_path).unwrap()).unwrap();
            for item in doc.scene().unwrap().items() {
                if let Shape::Strokes(_, _, _, t) | Shape::Text(_, t, ..) = &item.shape {
                    println!("SAYS {}|{t}", tree.name_path(&n.instance_path));
                }
            }
        }
    }
}

/// A sheet can refer to parts in other copies of itself, or in files never opened.
/// Reparse only when the requested names, instances, or sources have changed.
#[derive(PartialEq)]
pub(super) struct FieldSources {
    keys: std::collections::BTreeSet<String>,
    files: Vec<(PathBuf, Vec<String>, Option<u64>, Option<crate::engine::Stamp>)>,
}

fn collect_fields(
    root: &Sexpr, project: &str, copies: &[String], keys: &std::collections::BTreeSet<String>,
    templates: &[(String, bool)], values: &mut HashMap<String, String>,
) {
    for symbol in root.all("symbol") {
        let Some(id) = symbol.get("uuid").map(|n| n.arg(0)) else { continue };
        for path in copies {
            let reference = match symbol.get("instances") {
                Some(_) => crate::engine::reference_unit(symbol, project, Some(path)).map(|r| r.0),
                None => crate::engine::part_field(symbol, None, "REFERENCE"),
            };
            let Some(reference) = reference else { continue };
            let full = format!("{path}/{id}");
            for key in keys {
                let Some((address, field)) = key.split_once(':') else { continue };
                if address.eq_ignore_ascii_case(&reference)
                    || address.trim_start_matches('/').eq_ignore_ascii_case(full.trim_start_matches('/'))
                {
                    values.entry(key.clone()).or_insert_with(|| {
                        crate::engine::part_field(symbol, Some(reference.clone()), field)
                            .or_else(|| crate::engine::is_unset(field, templates).then(String::new))
                            .unwrap_or_else(|| format!("<Unresolved: {reference}:{field}>"))
                    });
                }
            }
        }
    }
}

pub(super) fn follow_fields(
    tree: &HierarchyTree, project: &str, sheet: &mut Sheet, parked: &mut HashMap<PathBuf, Sheet>,
) -> Result<(), String> {
    let keys = sheet.doc.remote_keys();
    if keys.is_empty() {
        sheet.field_sources = None;
        return Ok(());
    }
    let mut sources = FieldSources { keys, files: Vec::new() };
    for file in tree.unique_files() {
        let copies = tree.find_by_file(&file).into_iter().filter(|n| !n.looped)
            .map(|n| tree.kicad_instance_path(n)).collect();
        let live = std::iter::once(&mut *sheet).chain(parked.values_mut())
            .find(|s| is_file(&file, s.doc.path()));
        let revision = live.map(|s| s.doc.field_revision()).transpose()?;
        let stamp = crate::engine::Stamp::of(&file);
        sources.files.push((file, copies, revision, stamp));
    }
    if sheet.field_sources.as_ref() == Some(&sources) {
        return Ok(());
    }
    let templates = sheet.doc.field_templates();
    let mut values = HashMap::new();
    for (file, copies, _, _) in &sources.files {
        let text = match std::iter::once(&mut *sheet).chain(parked.values_mut()).find(|s| is_file(file, s.doc.path())) {
            Some(s) => s.doc.text()?,
            None => match std::fs::read_to_string(file) {
                Ok(t) => t,
                Err(_) => continue,
            },
        };
        if let Ok(root) = sexpr::parse(&text) {
            collect_fields(&root, project, copies, &sources.keys, &templates, &mut values);
        }
    }
    if sheet.doc.show_remote(values)? {
        sheet.refresh()?;
    }
    sheet.field_sources = Some(sources);
    Ok(())
}

#[core::prelude::v1::test]
fn cross_sheet_fields_follow_instances_and_unsaved_values() {
    let copies = ["/root/a".into(), "/root/b".into()];
    let keys = ["R22:VALUE", "/root/b/id:REFERENCE", "root/a/id:REFERENCE", "R1:VALUE", "R21:Missing", "R21:MPN"]
        .map(String::from).into_iter().collect();
    for value in ["10k", "47k"] {
        let root = sexpr::parse(&format!(r#"(kicad_sch (symbol (uuid "id")
            (property "Reference" "R1") (property "Value" "{value}")
            (instances (project "demo"
                (path "/root/a" (reference "R21"))
                (path "/root/b" (reference "R22"))))))"#)).unwrap();
        let mut values = HashMap::new();
        collect_fields(&root, "demo", &copies, &keys, &[("MPN".into(), true)], &mut values);
        assert_eq!(values["R22:VALUE"], value);
        assert_eq!(values["/root/b/id:REFERENCE"], "R22");
        assert_eq!(values["root/a/id:REFERENCE"], "R21");
        assert_eq!(values["R21:Missing"], "<Unresolved: R21:Missing>");
        assert_eq!(values["R21:MPN"], "");
        assert!(!values.contains_key("R1:VALUE"));
    }
}

#[core::prelude::v1::test]
#[ignore = "KICAD_TEST_FILE=issue24044.kicad_sch, Blood engine"]
fn cross_sheet_live_fields() {
    use crate::canvas::Shape;
    let tree = HierarchyTree::from_root(std::env::var_os("KICAD_TEST_FILE").unwrap().as_ref()).unwrap();
    let open = |file: &Path| {
        let mut doc = Document::open(file).unwrap();
        let scene = doc.scene().unwrap();
        Sheet::new((doc, scene, vec![], vec![], None))
    };
    let mut root = open(&tree.root_file);
    let mut parked = HashMap::new();
    let text = "Other=${R4:VALUE}";
    root.doc.apply(&Edit::Text { layer: String::new(), at: [55., 55.], text: text.into(), height: 1., pen: None }).unwrap();
    root.refresh().unwrap();
    let check = |root: &mut Sheet, parked: &mut HashMap<PathBuf, Sheet>, expected: &str| {
        follow_fields(&tree, "issue24044", root, parked).unwrap();
        assert!(root.doc.scene().unwrap().items().iter().any(|item| match &item.shape {
            Shape::Strokes(_, _, _, t) | Shape::Text(_, t, ..) => t == expected,
            _ => false,
        }), "missing {expected}");
        assert!(root.doc.text().unwrap().contains(text));
    };
    check(&mut root, &mut parked, "Other=R");
    let path = tree.root_file.with_file_name("channels.kicad_sch");
    let mut child = open(&path);
    let id = child.doc.find("97ecaf85-c6c2-4f60-8f56-32ec0e6c2cc9").unwrap();
    child.doc.apply(&Edit::SetProperty { id, key: "Value".into(), value: "47k".into() }).unwrap();
    parked.insert(path.clone(), child);
    check(&mut root, &mut parked, "Other=47k");
    parked.get_mut(&path).unwrap().doc.undo().unwrap();
    check(&mut root, &mut parked, "Other=R");
}

#[core::prelude::v1::test]
#[ignore = "KICAD_TEST_FILE pointing to KiCad issue23403.kicad_sch"]
fn separate_project_roots_resolve_cross_sheet_fields() {
    let file = std::env::var_os("KICAD_TEST_FILE").unwrap();
    let tree = HierarchyTree::from_root(Path::new(&file)).unwrap();
    let key = "/ccc7e5dc-77b6-4792-b9b6-8eaa039374d5/721e2e69-2870-4f3f-9d5a-3b28fa2c5f6b/6dcb05a7-9e4a-4970-ba31-6b35737319d7:REFERENCE";
    let keys = [key.to_owned(), "C1:VALUE".to_owned()].into_iter().collect();
    let mut values = HashMap::new();
    for file in tree.unique_files() {
        let copies: Vec<_> = tree.find_by_file(&file).into_iter().map(|n| tree.kicad_instance_path(n)).collect();
        let root = sexpr::parse(&std::fs::read_to_string(file).unwrap()).unwrap();
        collect_fields(&root, "issue23403", &copies, &keys, &[("MPN".into(), true)], &mut values);
    }
    assert_eq!(values[key], "C1");
    assert_eq!(values["C1:VALUE"], "C_Small_US");
}

#[core::prelude::v1::test]
fn place_carries_root_project_file_for_subfolder_child() {
    let dir = tempfile::tempdir().unwrap();
    let sub = dir.path().join("sub");
    std::fs::create_dir_all(&sub).unwrap();
    let root = dir.path().join("demo.kicad_sch");
    let child = sub.join("demo.kicad_sch");
    std::fs::write(
        dir.path().join("demo.kicad_pro"),
        r#"{"meta":{"filename":"demo.kicad_pro","version":3}}"#,
    )
    .unwrap();
    std::fs::write(
        &root,
        r#"(kicad_sch (version 20260306) (uuid "00000000-0000-4000-8000-000000000001")
            (sheet (at 20 20) (size 10 10) (uuid "00000000-0000-4000-8000-000000000002")
                (property "Sheetname" "Sub" (at 20 19 0))
                (property "Sheetfile" "sub/demo.kicad_sch" (at 20 31 0))))"#,
    )
    .unwrap();
    std::fs::write(
        &child,
        r#"(kicad_sch (version 20260306) (uuid "00000000-0000-4000-8000-000000000003"))"#,
    )
    .unwrap();

    let tree = HierarchyTree::from_root(&root).unwrap();
    let child_place = place(&tree, "/00000000-0000-4000-8000-000000000002").unwrap();
    assert_eq!(child_place.project_file, Some(dir.path().join("demo.kicad_pro")));
}

/// Create a new top-level schematic sheet and register it in `<project>.kicad_pro`'s
/// `schematic.top_level_sheets` array (preserving existing project keys and the primary root sheet).
pub(crate) fn create_top_sheet(project_file: &Path, name: &str, filename: &str) -> Result<PathBuf, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err("Top-level sheet name cannot be empty.".into());
    }
    let raw = filename.trim().replace('\\', "/");
    if raw.is_empty() || raw.starts_with('/') || raw.contains(':') {
        return Err("Top-level sheet filename must be relative to the project folder.".into());
    }
    let rel = if raw.to_ascii_lowercase().ends_with(".kicad_sch") {
        raw
    } else {
        format!("{raw}.kicad_sch")
    };
    if Path::new(&rel).components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_))) {
        return Err("Top-level sheet filename cannot escape the project folder.".into());
    }
    let dir = project_file.parent().ok_or("Project file has no parent folder.")?;
    let target = dir.join(&rel);

    let mut proj: serde_json::Value = if project_file.is_file() {
        let bytes = std::fs::read(project_file).map_err(|e| format!("{}: {e}", project_file.display()))?;
        crate::engine::jsonc::parse(&bytes).map_err(|e| format!("{}: {e}", project_file.display()))?
    } else {
        serde_json::json!({
            "meta": {
                "filename": project_file.file_name().unwrap_or_default().to_string_lossy(),
                "version": 3
            }
        })
    };
    let root_obj = proj.as_object_mut().ok_or("Project file root must be a JSON object.")?;
    let sch_obj = root_obj
        .entry("schematic")
        .or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()))
        .as_object_mut()
        .ok_or("Project file `schematic` section must be a JSON object.")?;
    let tops = sch_obj
        .entry("top_level_sheets")
        .or_insert_with(|| serde_json::Value::Array(Vec::new()))
        .as_array_mut()
        .ok_or("Project file `schematic.top_level_sheets` must be an array.")?;

    // Seed the primary root sheet if `top_level_sheets` was empty so it stays the first top sheet.
    let primary_file = project_file.with_extension("kicad_sch");
    let primary_name = primary_file
        .file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    if tops.is_empty() && !primary_name.is_empty() {
        let primary_uuid = std::fs::read_to_string(&primary_file)
            .ok()
            .and_then(|t| sexpr::parse(&t).ok())
            .and_then(|s| s.get("uuid").map(|u| u.arg(0)))
            .unwrap_or_default();
        let primary_stem = project_file
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        tops.push(serde_json::json!({
            "filename": primary_name,
            "name": primary_stem,
            "uuid": primary_uuid,
        }));
    }

    if tops.iter().any(|e| {
        e["filename"]
            .as_str()
            .map(|f| f.trim().replace('\\', "/").eq_ignore_ascii_case(&rel))
            .unwrap_or(false)
    }) {
        return Err(format!("Top-level sheet '{rel}' is already registered in this project."));
    }

    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    if !target.exists() {
        project::make_schematic(&target, Some(&project_file.with_extension("kicad_sch")))?;
    }
    let sheet_uuid = std::fs::read_to_string(&target)
        .ok()
        .and_then(|t| sexpr::parse(&t).ok())
        .and_then(|s| s.get("uuid").map(|u| u.arg(0)))
        .unwrap_or_default();

    tops.push(serde_json::json!({
        "filename": rel,
        "name": name,
        "uuid": sheet_uuid,
    }));

    let out = serde_json::to_string_pretty(&proj).map_err(|e| e.to_string())?;
    std::fs::write(project_file, format!("{out}\n")).map_err(|e| format!("{}: {e}", project_file.display()))?;
    Ok(target)
}

#[core::prelude::v1::test]
fn a_new_sheet_has_the_older_format_of_its_project() {
    for (version, made) in [(20230121, 20230121), (20231120, 20231120), (20250114, 20250114), (20260306, 20260306), (20261130, 20260306)] {
        let dir = tempfile::tempdir().unwrap();
        let (top, new) = (dir.path().join("top.kicad_sch"), dir.path().join("new.kicad_sch"));
        std::fs::write(&top, format!("(kicad_sch (version {version}) (generator eeschema))")).unwrap();
        project::make_schematic(&new, Some(&top)).unwrap();
        let text = std::fs::read_to_string(&new).unwrap();
        assert_eq!(crate::editors::board_format::version_of(&text), Some(made), "{text}");
        let sheet = sexpr::parse(&text).unwrap();
        assert_eq!((sheet.get("uuid").unwrap().arg(0).len(), sheet.get("generator_version").is_some()), (36, made == 20260306));
        assert!(project::make_schematic(&new, Some(&top)).is_err(), "a file that is there stays");
    }
}
#[core::prelude::v1::test]
fn create_top_sheet_registers_in_project_and_loads_in_hierarchy() {
    let dir = tempfile::tempdir().unwrap();
    let pro = dir.path().join("demo.kicad_pro");
    let root = dir.path().join("demo.kicad_sch");
    std::fs::write(&pro, r#"{"meta":{"filename":"demo.kicad_pro","version":3}}"#).unwrap();
    project::make_schematic(&root, None).unwrap();

    let added = create_top_sheet(&pro, "Power Supply", "power_top").unwrap();
    assert_eq!(added, dir.path().join("power_top.kicad_sch"));
    assert!(added.is_file());

    // Duplicate (case-insensitive) and traversal are refused.
    assert!(create_top_sheet(&pro, "Dup", "POWER_TOP.kicad_sch").is_err());
    assert!(create_top_sheet(&pro, "Bad", "../escape.kicad_sch").is_err());

    let tree = HierarchyTree::from_root(&root).unwrap();
    let top_nodes: Vec<_> = tree.nodes.iter().filter(|n| n.depth == 0).collect();
    assert_eq!(top_nodes.len(), 2);
    assert_eq!(top_nodes[1].name, "Power Supply");
    assert_eq!(top_nodes[1].file, added);
}

#[core::prelude::v1::test]
#[ignore = "requires isolated X display and Blood runtime"]
fn add_top_sheet_through_prompt_updates_hierarchy_and_opens_sheet() {
    crate::window_test::on_main(add_top_sheet_in_window)
}

#[cfg(test)]
fn add_top_sheet_in_window() {
    use gpui::{AppContext, Application, WindowOptions};
    use std::{cell::Cell, rc::Rc};

    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let pro = dir.join("demo.kicad_pro");
    let root = dir.join("demo.kicad_sch");
    std::fs::write(&pro, r#"{"meta":{"filename":"demo.kicad_pro","version":3}}"#).unwrap();
    project::make_schematic(&root, None).unwrap();

    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, root_path) = (made.clone(), root.clone());
        let window = cx
            .open_window(WindowOptions::default(), |window, cx| {
                let pane = cx.new(|cx| {
                    KicadBloodPane::new(
                        Options { started: Instant::now(), path: Some(root_path), socket: None, timings: false },
                        window,
                        cx,
                    )
                });
                keep.replace(Some(pane.clone()));
                pane
            })
            .unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            let until = async |cx: &mut gpui::AsyncApp, ready: &dyn Fn(&KicadBloodPane) -> bool| {
                for _ in 0..200 {
                    if pane.update(cx, |p, _| ready(p)).unwrap() {
                        return true;
                    }
                    cx.background_executor().timer(Duration::from_millis(25)).await;
                }
                false
            };
            assert!(
                until(cx, &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.hierarchy.tree.is_some()).await,
                "initial schematic opened"
            );

            // Trigger AddTopSheet via HierarchyAction, then answer both prompts.
            window
                .update(cx, |p, window, cx| {
                    p.handle_hierarchy_action(HierarchyAction::AddTopSheet, window, cx);
                    assert!(matches!(p.prompt.as_ref().map(|pr| &pr.ask), Some(Ask::TopSheetName)));
                    p.prompt.as_mut().unwrap().value = "Power Supply".into();
                    p.answer(window, cx);
                    assert!(matches!(
                        p.prompt.as_ref().map(|pr| (&pr.ask, pr.value.as_str())),
                        Some((Ask::TopSheetFile { name }, "Power_Supply.kicad_sch")) if name == "Power Supply"
                    ));
                    p.prompt.as_mut().unwrap().value = "power_top.kicad_sch".into();
                    p.answer(window, cx);
                })
                .unwrap();

            let added = dir.join("power_top.kicad_sch");
            assert!(added.is_file(), "new top-level sheet file created on disk");
            assert!(
                until(cx, &|p| {
                    p.sheets
                        .get(&EditorMode::Schematic)
                        .is_some_and(|s| is_file(s.doc.path(), &added))
                })
                .await,
                "new top-level sheet opened as active sheet"
            );

            pane.update(cx, |p, _| {
                let tree = p.hierarchy.tree.as_ref().unwrap();
                let tops: Vec<_> = tree.nodes.iter().filter(|n| n.depth == 0).collect();
                assert_eq!(tops.len(), 2, "two top-level sheets in hierarchy");
                assert_eq!(tops[1].name, "Power Supply");
                assert!(is_file(&tops[1].file, &added));
                assert_eq!(p.hierarchy.active_path, tops[1].instance_path);
            })
            .unwrap();

            // Verify .kicad_pro contains both top_level_sheets entries.
            let proj: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&pro).unwrap()).unwrap();
            let tops = proj["schematic"]["top_level_sheets"].as_array().unwrap();
            assert_eq!(tops.len(), 2);
            assert_eq!(tops[0]["filename"], "demo.kicad_sch");
            assert_eq!(tops[1]["filename"], "power_top.kicad_sch");
            assert_eq!(tops[1]["name"], "Power Supply");

            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        })
        .detach();
    });
    assert!(done.get(), "top-level sheet creation window test did not finish");
}
