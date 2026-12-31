//! Multi-sheet hierarchical schematic navigation: tree model, multi-instance sheet paths,
//! breadcrumb bar, and collapsible sheet-tree sidebar.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{App, MouseButton, SharedString, Window, div, prelude::*, px};

use super::sexpr::{self, Sexpr};
use crate::engine::{Stamp, TextMark};
use crate::theme::Theme;
use crate::ui::icons::{Icon, icon};

/// A hierarchical sheet pin declared on a `(sheet ...)` block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetPinSummary {
    pub name: String,
    pub direction: String,
}

/// One sheet instance in a KiCad schematic hierarchy.
///
/// Multi-instance sheets (for example `Quad_Power_Profiler`'s 4x `channel.kicad_sch`)
/// produce distinct `SheetNode`s with unique `instance_path`s pointing to the same `file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SheetNode {
    /// Tree key relative to the primary sheet, or /@<uuid> followed by a secondary sheet path.
    pub instance_path: String,
    /// Sheet UUID from the parent `(sheet (uuid ...))` block, or root schematic UUID.
    pub sheet_uuid: String,
    /// Netlist tstamps omit the top and keep an empty segment for a missing
    /// UUID. The navigation path instead synthesizes a unique sheet-N key.
    pub(crate) netlist_path: String,
    /// Display name (Sheetname property, or file stem for root).
    pub name: String,
    /// Text variables can differ from navigation names and resolved paths.
    pub variable_name: String,
    pub variable_file: String,
    /// Absolute or project-relative path to the `.kicad_sch` file.
    pub file: PathBuf,
    /// Canonicalized file path cached at tree construction for alias-safe matching.
    canonical_file: PathBuf,
    /// The page as KiCad has it, which need not be a number. Can be empty.
    pub page: String,
    /// Nesting depth (`0` for root).
    pub depth: usize,
    /// Number of placed component symbols in this sheet file.
    pub symbol_count: usize,
    /// Number of wire segments in this sheet file.
    pub wire_count: usize,
    /// Hierarchical pins declared on this sheet block.
    pub pins: Vec<SheetPinSummary>,
    /// True when the referenced `.kicad_sch` file does not exist on disk.
    pub missing: bool,
    /// True when traversing this sheet would create a cycle.
    pub looped: bool,
}

impl SheetNode {
    /// PCB footprint links omit the top sheet UUID, including for secondary roots.
    pub(crate) fn board_path(&self) -> &str {
        match self.instance_path.strip_prefix("/@") {
            Some(path) => path.find('/').map_or("", |i| &path[i..]),
            None => self.instance_path.trim_end_matches('/'),
        }
    }

    /// The page as KiCad prints it.
    pub fn printed_page(&self) -> &str {
        if self.page.is_empty() { "#" } else { &self.page }
    }
}

/// Complete hierarchical tree of a KiCad schematic project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HierarchyTree {
    pub root_file: PathBuf,
    pub projectless: bool,
    pub root_uuid: String,
    pub nodes: Vec<SheetNode>,
}

/// Resolved location of a symbol reference (including per-instance refs in multi-instance sheets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SymbolInstanceLocation {
    pub reference: String,
    pub symbol_uuid: String,
    pub sheet_file: PathBuf,
    pub instance_path: String,
    pub sheet_name: String,
    pub unit: u32,
}

fn projectless_path(file: &Path) -> PathBuf {
    if file.is_absolute() && let Ok(here) = std::env::current_dir() {
        for (levels, base) in here.ancestors().enumerate() {
            if let Ok(rest) = file.strip_prefix(base) {
                return PathBuf::from("../".repeat(levels)).join(rest);
            }
        }
    }
    file.to_owned()
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn parse_sch_file(path: &Path) -> Result<Sexpr, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    sexpr::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// What the tree of sheets needs of a file: its sheets, and how many symbols and wires there are.
fn stub(tree: &Sexpr) -> Sexpr {
    let of = |n: &Sexpr| match n.key() {
        "uuid" | "sheet_instances" | "sheet" => Some(n.clone()),
        key @ ("symbol" | "wire") => Some(Sexpr::List(vec![sexpr::atom(key)])),
        _ => None,
    };
    Sexpr::List(std::iter::once(sexpr::atom("kicad_sch")).chain(tree.items().iter().filter_map(of)).collect())
}

thread_local! {
    /// The stubs of the files that were read last. A large project takes a tenth of a second to read, and
    /// every pane reads its tree again when a sheet symbol is changed in one of them.
    pub(super) static STUBS: std::cell::RefCell<HashMap<PathBuf, (TextMark, Sexpr)>> = Default::default();
    /// How many files were read for trees.
    #[cfg(test)]
    pub(super) static READ: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The stub of a file, from the text that `text` gives unless it is as `mark` says it was then.
pub(super) fn stub_of(id: PathBuf, mark: Option<TextMark>, text: impl FnOnce() -> Result<String, String>) -> Result<Sexpr, String> {
    if let Some(mark) = &mark
        && let Some(kept) = STUBS.with_borrow(|all| all.get(&id).filter(|k| k.0 == *mark).map(|k| k.1.clone()))
    {
        return Ok(kept);
    }
    #[cfg(test)]
    READ.set(READ.get() + 1);
    let read = stub(&sexpr::parse(&text()?).map_err(|e| format!("{}: {e}", id.display()))?);
    STUBS.with_borrow_mut(|all| {
        // Enough for the largest projects, and nothing is lost but time.
        if all.len() > 2000 { all.clear(); }
        match mark {
            Some(mark) => _ = all.insert(id, (mark, read.clone())),
            None => _ = all.remove(&id),
        }
    });
    Ok(read)
}

fn sheet_prop(sheet: &Sexpr, a: &str, b: &str) -> String {
    sheet
        .all("property")
        .find(|p| {
            let k = p.arg(0);
            k == a || k == b
        })
        .map(|p| p.arg(1))
        .unwrap_or_default()
}

/// The page of a sheet block in the copy of its parent at `path`, KiCad's full path of it.
fn sheet_page(sheet: &Sexpr, path: &str) -> Option<String> {
    let projects = sheet.get("instances")?.all("project");
    let page = projects.flat_map(|p| p.all("path")).find(|p| p.arg(0) == path)?.get("page")?.arg(0);
    (!page.is_empty()).then_some(page)
}

/// The sheet block with this page in that copy of its parent.
pub(crate) fn with_page(sheet: &Sexpr, project: &str, path: &str, page: &str) -> Sexpr {
    use sexpr::{list, quote};
    let mut sheet = sheet.clone();
    let said = || list("page", [quote(page)]);
    let new = || list("path", [quote(path), said()]);
    let Some(all) = sheet.items_mut().iter_mut().find(|n| n.key() == "instances") else {
        sheet.items_mut().push(list("instances", [list("project", [quote(project), new()])]));
        return sheet;
    };
    for project in all.items_mut().iter_mut().filter(|n| n.key() == "project") {
        if let Some(copy) = project.items_mut().iter_mut().find(|n| n.key() == "path" && n.arg(0) == path) {
            match copy.items_mut().iter_mut().find(|n| n.key() == "page") {
                Some(old) => *old = said(),
                None => copy.items_mut().push(said()),
            }
            return sheet;
        }
    }
    match all.items_mut().iter_mut().find(|n| n.key() == "project" && n.arg(0) == project) {
        Some(own) => own.items_mut().push(new()),
        None => all.items_mut().push(list("project", [quote(project), new()])),
    }
    sheet
}

/// As KiCad does on opening: a page belongs to the first sheet that has it, parents first and then
/// by place, and each later one gets the lowest number that is free, those of low pages first.
fn repair_pages(nodes: &mut [SheetNode]) {
    let reserved: BTreeSet<String> = nodes.iter().map(|n| n.page.clone()).filter(|p| !p.is_empty()).collect();
    let (mut taken, mut next) = (BTreeSet::new(), 1u32);
    let mut order: Vec<usize> = (0..nodes.len()).filter(|&i| !nodes[i].looped).collect();
    order.sort_by(|&a, &b| page_order(&nodes[a].page, &nodes[b].page));
    for i in order {
        let node = &mut nodes[i];
        if taken.insert(node.page.clone()) {
            continue;
        }
        while reserved.contains(&next.to_string()) || taken.contains(&next.to_string()) {
            next += 1;
        }
        node.page = next.to_string();
        taken.insert(node.page.clone());
    }
}

/// Pages in KiCad's order: numbers, then the others, those without one last.
fn page_order(a: &str, b: &str) -> std::cmp::Ordering {
    let key = |p: &str| (p.is_empty(), p.parse::<i64>().map_or((true, 0), |n| (false, n)), super::library::natural(p));
    key(a).cmp(&key(b))
}

/// Each sheet followed by those inside it, siblings by page.
fn by_page(nodes: Vec<SheetNode>) -> Vec<SheetNode> {
    fn add(parent: usize, nodes: &[SheetNode], out: &mut Vec<SheetNode>) {
        out.push(nodes[parent].clone());
        let deep = nodes[parent].depth;
        let inside = (parent + 1..nodes.len()).take_while(|&i| nodes[i].depth > deep);
        let mut children: Vec<usize> = inside.filter(|&i| nodes[i].depth == deep + 1).collect();
        children.sort_by(|&a, &b| page_order(&nodes[a].page, &nodes[b].page));
        for child in children {
            add(child, nodes, out);
        }
    }
    let mut out = Vec::with_capacity(nodes.len());
    for (i, node) in nodes.iter().enumerate() {
        if node.depth == 0 { add(i, &nodes, &mut out); }
    }
    out
}

fn sheet_pins(sheet: &Sexpr) -> Vec<SheetPinSummary> {
    sheet
        .all("pin")
        .map(|p| SheetPinSummary {
            name: p.arg(0),
            direction: p.arg(1),
        })
        .collect()
}

fn count_symbols_and_wires(root: &Sexpr) -> (usize, usize) {
    let symbols = root.all("symbol").count();
    let wires = root.all("wire").count();
    (symbols, wires)
}

/// Sheetfile is stored verbatim. Only filesystem lookups use the root
/// project's variables, once, even several directories below the root.
#[derive(Default)]
pub(crate) struct SheetPaths {
    vars: HashMap<String, String>,
    root: PathBuf,
}

fn local_clock_hms() -> (i64, i64, i64) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    #[cfg(unix)]
    let offset = {
        let mut local = unsafe { std::mem::zeroed::<libc::tm>() };
        let seconds = now as libc::time_t;
        if unsafe { !libc::localtime_r(&seconds, &mut local).is_null() } {
            local.tm_gmtoff as i64
        } else {
            0
        }
    };
    #[cfg(windows)]
    let offset = {
        use windows_sys::Win32::{Foundation::FILETIME, Storage::FileSystem::FileTimeToLocalFileTime};
        let ticks = (now + 11_644_473_600) * 10_000_000;
        let utc = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
        let mut local = utc;
        if unsafe { FileTimeToLocalFileTime(&utc, &mut local) } != 0 {
            let here = (i64::from(local.dwHighDateTime) << 32) | i64::from(local.dwLowDateTime);
            (here - ticks) / 10_000_000
        } else {
            0
        }
    };
    #[cfg(not(any(unix, windows)))]
    let offset = 0;
    let s = (now + offset).rem_euclid(86400);
    (s / 3600, (s / 60) % 60, s % 60)
}

fn is_git_sha(s: &str) -> bool {
    s.len() == 40 && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn git_head_hash(path: &Path) -> String {
    let mut cur = path.parent();
    while let Some(dir) = cur {
        let dot_git = dir.join(".git");
        let (own, common) = if dot_git.join("HEAD").is_file() {
            (Some(dot_git.clone()), Some(dot_git))
        } else if let Ok(ptr) = std::fs::read_to_string(&dot_git) {
            let line = ptr.trim();
            if let Some(rest) = line.strip_prefix("gitdir:") {
                let target = PathBuf::from(rest.trim());
                let own = if target.is_absolute() { target } else { dir.join(target) };
                let common = std::fs::read_to_string(own.join("commondir"))
                    .ok()
                    .map(|s| s.trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .map(|rel| {
                        let p = PathBuf::from(rel);
                        if p.is_absolute() { p } else { own.join(p) }
                    })
                    .unwrap_or_else(|| own.clone());
                (Some(own), Some(common))
            } else {
                (None, None)
            }
        } else {
            (None, None)
        };
        if let (Some(own), Some(common)) = (own, common) {
            if let Ok(head) = std::fs::read_to_string(own.join("HEAD")) {
                let h = head.trim();
                if is_git_sha(h) {
                    return h.to_owned();
                }
                if let Some(r) = h.strip_prefix("ref:") {
                    let r = r.trim();
                    for base in [&own, &common] {
                        if let Ok(t) = std::fs::read_to_string(base.join(r)) {
                            let s = t.trim();
                            if is_git_sha(s) {
                                return s.to_owned();
                            }
                        }
                    }
                    if let Ok(packed) = std::fs::read_to_string(common.join("packed-refs")) {
                        for line in packed.lines() {
                            let s = line.trim();
                            if s.len() > 41 && s.as_bytes()[40] == b' ' && &s[41..] == r && is_git_sha(&s[..40]) {
                                return s[..40].to_owned();
                            }
                        }
                    }
                }
            }
            return "no hash".into();
        }
        cur = dir.parent();
    }
    "no hash".into()
}

impl SheetPaths {
    fn new(root: &Path, settings: &serde_json::Value) -> Self {
        let mut vars: HashMap<_, _> = crate::engine::of_project(settings).into_iter().collect();
        vars.insert("PROJECTNAME".into(), if settings.is_null() { String::new() } else { stem(root) });
        let (h, m, s) = local_clock_hms();
        vars.insert("CURRENT_DATE".into(), crate::engine::today());
        vars.insert("CURRENT_TIME_HH_MM_SS".into(), format!("{h:02}h{m:02}m{s:02}s"));
        vars.insert("CURRENT_TIME_LOCALE".into(), format!("{h:02}:{m:02}:{s:02}"));
        Self { vars, root: root.to_path_buf() }
    }

    pub(crate) fn load(root: &Path) -> Self {
        let settings = std::fs::read(root.with_extension("kicad_pro")).ok()
            .and_then(|bytes| crate::engine::jsonc::parse(&bytes).ok()).unwrap_or_default();
        Self::new(root, &settings)
    }

    pub(crate) fn for_ancestors(ancestors: &[PathBuf]) -> Self {
        ancestors.last().map(|file| Self::load(file)).unwrap_or_default()
    }

    pub(crate) fn resolve(&self, stored: &str) -> String {
        let mut out = String::new();
        let mut rest = stored;
        let mut vcs: Option<String> = None;
        while let Some((prefix, tail)) = rest.split_once("${") {
            out.push_str(prefix);
            let (key, after) = tail.split_once('}').unwrap_or((tail, ""));
            if key == "VCSHASH" || key == "VCSSHORTHASH" {
                let hash = vcs.get_or_insert_with(|| git_head_hash(&self.root));
                if key == "VCSSHORTHASH" && hash.len() > 8 {
                    out.push_str(&hash[..8]);
                } else {
                    out.push_str(hash);
                }
            } else if let Some(value) = self.vars.get(key) {
                out.push_str(value);
            } else if !key.is_empty() {
                out.push_str("${");
                out.push_str(key);
                out.push('}');
            }
            rest = after;
        }
        out.push_str(rest);
        out.replace('\\', "/")
    }
}

/// What a walk down the sheets needs: each file once, and what the root says of all.
struct Walk<'a> {
    paths: SheetPaths,
    read: &'a mut dyn FnMut(&Path) -> Result<Sexpr, String>,
    files: HashMap<PathBuf, Option<Rc<Sexpr>>>,
    root_uuid: String,
    /// Pages by path without the root, as KiCad 6 had them.
    old: HashMap<String, String>,
    out: Vec<SheetNode>,
}

impl Walk<'_> {
    fn file(&mut self, file: &Path) -> Option<Rc<Sexpr>> {
        if !self.files.contains_key(file) {
            // It can be open, or the engine have it, before it is written for the first time.
            let read = (self.read)(file).ok().map(Rc::new);
            self.files.insert(file.to_owned(), read);
        }
        self.files[file].clone()
    }
    fn children(&mut self, file: &Path, parent_path: &str, stamps: &str, depth: usize, trail: &mut Vec<PathBuf>) {
        let Some(root) = self.file(file) else { return };
        let dir = file.parent().unwrap_or(Path::new("."));
        let mut children: Vec<&Sexpr> = root.all("sheet").collect();
        let place = |s: &Sexpr, i| s.get("at").and_then(|a| a.num(i)).unwrap_or_default();
        let uuid = |s: &Sexpr| s.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
        children.sort_by(|a, b| {
            place(a, 0).total_cmp(&place(b, 0)).then(place(a, 1).total_cmp(&place(b, 1))).then_with(|| uuid(a).cmp(&uuid(b)))
        });
        let parent_path = parent_path.trim_end_matches('/');
        let parent_full = format!("/{}{parent_path}", self.root_uuid);
        for (idx, sheet) in children.into_iter().enumerate() {
            let name = sheet.sheet_name().unwrap_or_else(|| format!("Sheet {}", idx + 1));
            let variable_file = sheet.sheet_file().unwrap_or_default();
            let child_file = dir.join(self.paths.resolve(&variable_file));
            let netlist_path = format!("{stamps}{}/", uuid(sheet));
            let uuid = Some(uuid(sheet)).filter(|u| !u.is_empty()).unwrap_or_else(|| format!("sheet-{}", idx + 1));
            let instance_path = format!("{parent_path}/{uuid}");
            let looped = trail.contains(&child_file);
            let missing = !child_file.is_file();
            let inside = if variable_file.is_empty() || looped { None } else { self.file(&child_file) };
            let known = inside.is_some();
            let (symbol_count, wire_count) = inside.map(|s| count_symbols_and_wires(&s)).unwrap_or_default();
            let page = sheet_page(sheet, &parent_full).or_else(|| self.old.get(&instance_path).cloned()).unwrap_or_default();
            let canonical_file = std::fs::canonicalize(&child_file).unwrap_or_else(|_| child_file.clone());
            self.out.push(SheetNode {
                instance_path: instance_path.clone(),
                sheet_uuid: uuid, netlist_path: netlist_path.clone(),
                variable_name: name.clone(),
                variable_file,
                name,
                file: child_file.clone(),
                canonical_file,
                page,
                depth,
                symbol_count,
                wire_count,
                pins: sheet_pins(sheet),
                missing,
                looped,
            });
            if known && depth < 32 {
                trail.push(child_file.clone());
                self.children(&child_file, &instance_path, &netlist_path, depth + 1, trail);
                trail.pop();
            }
        }
    }
}

/// The file that an entry of a project's `top_level_sheets` names, from the folder of the project.
/// KiCad on Windows writes backslashes, which are the same file on every system.
pub(crate) fn top_sheet_file(entry: &serde_json::Value) -> Option<String> {
    let file = entry["filename"].as_str()?.trim().replace('\\', "/");
    (!file.is_empty()).then_some(file)
}

impl HierarchyTree {
    /// Parse a root `.kicad_sch` file and build its complete multi-sheet hierarchy tree.
    pub fn from_root(root_sch: &Path) -> Result<Self, String> {
        // The stamp is taken before the text, so that what changes meanwhile is read again.
        Self::read(root_sch, &mut |file| {
            let open = STUBS.with_borrow(|all| matches!(all.get(file), Some((TextMark::Open(..), _))));
            // Where an editor has the sheet, what is kept is the text in there.
            if open { return parse_sch_file(file) }
            stub_of(file.to_owned(), Stamp::of(file).map(TextMark::Disk), || std::fs::read_to_string(file).map_err(|e| format!("Cannot read {}: {e}", file.display())))
        })
    }

    /// The tree of files as `read` has them, which can be newer than on disk.
    pub(crate) fn read(root_sch: &Path, read: &mut dyn FnMut(&Path) -> Result<Sexpr, String>) -> Result<Self, String> {
        let root = Rc::new(read(root_sch)?);
        let bytes = std::fs::read(root_sch.with_extension("kicad_pro")).ok();
        let settings = bytes.map(|bytes| crate::engine::jsonc::parse(&bytes).unwrap_or(serde_json::Value::Null));
        Self::read_tops(root_sch, root, settings.as_ref(), read)
    }

    fn read_tops(root_sch: &Path, root: Rc<Sexpr>, project: Option<&serde_json::Value>,
        read: &mut dyn FnMut(&Path) -> Result<Sexpr, String>) -> Result<Self, String> {
        let dir = root_sch.parent().unwrap_or(Path::new("."));
        let settings = project.unwrap_or(&serde_json::Value::Null);
        let tops = settings["schematic"]["top_level_sheets"].as_array().map(Vec::as_slice).unwrap_or_default();
        let fallback = (settings.is_null() || settings.get("meta").is_some()) && project.is_some()
            && (tops.is_empty() || tops.iter().any(|t| top_sheet_file(t).is_some_and(|f| !dir.join(f).exists())));
        // Keep the open file's spelling (and its unsaved contents) when a top
        // sheet entry reaches it through a symlink or a relative directory alias.
        let primary = root_sch.canonicalize().ok();
        let mut main = &serde_json::Value::Null;
        let mut extra = Vec::new();
        for entry in tops {
            let Some(name) = top_sheet_file(entry) else { continue };
            let file = dir.join(name);
            if file == root_sch {
                main = entry;
            } else if primary.as_ref().is_some_and(|p| file.canonicalize().as_ref().ok() == Some(p)) {
                if main.is_null() { main = entry; }
            } else {
                extra.push((file, entry));
            }
        }
        let files = HashMap::from([(root_sch.to_path_buf(), Some(root))]);
        let mut walk = Walk { paths: SheetPaths::new(root_sch, settings), read, files, root_uuid: String::new(), old: HashMap::new(), out: vec![] };
        let mut seen = BTreeSet::new();
        for (file, entry) in std::iter::once((root_sch.to_owned(), main)).chain(extra) {
            let root = walk.file(&file);
            // A top-level instance UUID can differ from the screen UUID stored in its file.
            let uuid = entry["uuid"].as_str().filter(|s| !s.is_empty() && *s != "00000000-0000-0000-0000-000000000000")
                .map(str::to_owned).or_else(|| root.as_ref()?.get("uuid").map(|u| u.arg(0)).filter(|s| !s.is_empty()))
                .unwrap_or_else(|| "root".into());
            if !seen.insert(uuid.clone()) { continue; }
            let first = walk.out.is_empty();
            let name = entry["name"].as_str().filter(|s| !s.is_empty() && tops.len() > 1)
                .map(str::to_owned).unwrap_or_else(|| stem(&file));
            // Match eeschema.root_sheet without changing the breadcrumb or sheet paths.
            let variable_name = match entry["name"].as_str().filter(|s| !s.is_empty()) {
                Some(n) => crate::engine::net_shown(n),
                None if !entry.is_null() && tops.len() > 1 => String::new(),
                None if entry.is_null() && fallback => stem(&file),
                None => "Root".into(),
            };
            let variable_file = if project.is_none() {
                projectless_path(&file).to_string_lossy().into_owned()
            } else {
                file.file_name().unwrap_or_default().to_string_lossy().into_owned()
            };
            walk.root_uuid = uuid.clone();
            walk.old.clear();
            if let Some(all) = root.as_ref().and_then(|r| r.get("sheet_instances")) {
                walk.old.extend(all.all("path").filter_map(|p| Some((p.arg(0).trim_end_matches('/').to_owned(), p.get("page")?.arg(0)))));
            }
            let page = walk.old.get("").cloned().unwrap_or_else(|| (walk.out.len() + 1).to_string());
            let (symbol_count, wire_count) = root.as_ref().map(|r| count_symbols_and_wires(r)).unwrap_or_default();
            let start = walk.out.len();
            let canonical_file = std::fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
            walk.out.push(SheetNode {
                instance_path: "/".into(), netlist_path: "/".into(), sheet_uuid: uuid.clone(), name, variable_name, variable_file, file: file.clone(), canonical_file, page, depth: 0,
                symbol_count, wire_count, pins: vec![], missing: root.is_none(), looped: false,
            });
            walk.children(&file, "/", "/", 1, &mut vec![file.clone()]);
            // Keep primary paths compatible. A separate prefix distinguishes another root
            // from a sheet block of the same UUID, without adding a synthetic parent.
            if !first {
                for node in &mut walk.out[start..] {
                    node.instance_path = format!("/@{uuid}{}", node.instance_path.trim_end_matches('/'));
                }
            }
        }
        repair_pages(&mut walk.out);
        Ok(Self { projectless: project.is_none(), root_file: root_sch.to_path_buf(), root_uuid: walk.out[0].sheet_uuid.clone(), nodes: by_page(walk.out) })
    }

    /// How many sheets the schematic has, each copy counted.
    pub fn count(&self) -> usize {
        self.nodes.iter().filter(|n| !n.looped).count()
    }

    /// KiCad includes the root name in human-readable paths only for multi-root projects.
    pub fn name_path(&self, instance_path: &str) -> String {
        let single = !self.nodes.iter().any(|n| n.depth == 0 && n.instance_path != "/");
        self.breadcrumbs(instance_path).iter().skip(usize::from(single)).fold("/".to_owned(), |path, n| path + &n.name + "/")
    }

    pub fn find_by_path(&self, instance_path: &str) -> Option<&SheetNode> {
        self.nodes.iter().find(|n| n.instance_path == instance_path)
    }

    pub fn find_by_file(&self, file: &Path) -> Vec<&SheetNode> {
        // Batch callers iterate unique_files by spelling. Keep those groups
        // disjoint, falling back to disk identity only for a new spelling.
        let exact: Vec<_> = self.nodes.iter().filter(|n| n.file == file).collect();
        if !exact.is_empty() {
            return exact;
        }
        let Ok(target) = file.canonicalize() else { return exact };
        self.nodes.iter().filter(|n| n.canonical_file == target).collect()
    }

    /// KiCad's path of every copy of the sheet that `node` is one of, however its file is written there.
    pub fn copies_of(&self, node: &SheetNode) -> Vec<String> {
        let same = |n: &&SheetNode| !n.looped && (n.file == node.file || n.canonical_file == node.canonical_file);
        self.nodes.iter().filter(same).map(|n| self.kicad_instance_path(n)).collect()
    }

    /// Update live in-memory symbol and wire counts for every sheet instance referencing `file`.
    pub fn update_counts(&mut self, file: &Path, symbol_count: usize, wire_count: usize) {
        let mut canon = None;
        for node in &mut self.nodes {
            let same = if node.file == file || node.canonical_file == file {
                true
            } else {
                let target = canon.get_or_insert_with(|| std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf()));
                node.canonical_file == *target
            };
            if same {
                node.symbol_count = symbol_count;
                node.wire_count = wire_count;
            }
        }
    }

    /// Return all unique `.kicad_sch` files referenced by the hierarchy (in traversal order).
    pub fn unique_files(&self) -> Vec<PathBuf> {
        let mut seen = BTreeSet::new();
        let mut out = Vec::new();
        for node in &self.nodes {
            if !node.missing && seen.insert(node.file.clone()) {
                out.push(node.file.clone());
            }
        }
        out
    }

    /// Return the parent `SheetNode` of `instance_path`, if not already at root `"/"`.
    pub fn parent_of(&self, instance_path: &str) -> Option<&SheetNode> {
        if self.find_by_path(instance_path)?.depth == 0 {
            return None;
        }
        let parent_path = match instance_path.rfind('/') {
            Some(0) | None => "/",
            Some(idx) => &instance_path[..idx],
        };
        self.find_by_path(parent_path)
    }

    /// Return the direct children of `parent_instance_path`.
    pub fn children_of(&self, parent_instance_path: &str) -> Vec<&SheetNode> {
        let parent_depth = self
            .find_by_path(parent_instance_path)
            .map(|n| n.depth)
            .unwrap_or(0);
        let prefix = if parent_instance_path == "/" {
            "/".to_string()
        } else {
            format!("{parent_instance_path}/")
        };
        self.nodes
            .iter()
            .filter(|n| n.depth == parent_depth + 1 && n.instance_path.starts_with(&prefix)
                && (parent_instance_path != "/" || !n.instance_path.starts_with("/@")))
            .collect()
    }

    /// Return the breadcrumb chain from root (`"/"`) down to `instance_path`.
    pub fn breadcrumbs(&self, instance_path: &str) -> Vec<&SheetNode> {
        let mut chain = Vec::new();
        if !instance_path.starts_with("/@") && let Some(root) = self.find_by_path("/") {
            chain.push(root);
        }
        if instance_path == "/" {
            return chain;
        }
        let mut accum = String::new();
        for seg in instance_path.trim_start_matches('/').split('/') {
            if seg.is_empty() {
                continue;
            }
            accum.push('/');
            accum.push_str(seg);
            if let Some(node) = self.find_by_path(&accum) {
                chain.push(node);
            }
        }
        chain
    }

    /// The project's name, as the entries of its symbols have it.
    pub fn project(&self) -> String {
        self.root_file.file_stem().unwrap_or_default().to_string_lossy().into_owned()
    }

    /// Return the full KiCad `(instances (project ... (path ...)))` string for a `SheetNode`.
    pub fn kicad_instance_path(&self, node: &SheetNode) -> String {
        if let Some(path) = node.instance_path.strip_prefix("/@") {
            format!("/{path}")
        } else if node.instance_path == "/" {
            format!("/{}", self.root_uuid)
        } else {
            format!("/{}{}", self.root_uuid, node.instance_path)
        }
    }

    /// All sheets as KiCad counts them.
    pub fn in_page_order(&self) -> Vec<&SheetNode> {
        let mut all: Vec<&SheetNode> = self.nodes.iter().collect();
        all.sort_by(|a, b| page_order(&a.page, &b.page));
        all
    }

    /// Match a KiCad `(path "...")` string from a symbol's `(instances ...)` block to a `SheetNode`.
    fn match_kicad_path(&self, kicad_path: &str, file: &Path) -> Option<&SheetNode> {
        let trimmed = kicad_path.trim_end_matches('/');
        if let Some(node) = self.nodes.iter().find(|n| n.file == file && self.kicad_instance_path(n) == trimmed) {
            return Some(node);
        }
        // A matching suffix alone cannot distinguish copies under different top sheets.
        let single = !self.nodes.iter().any(|n| n.depth == 0 && n.instance_path != "/");
        self.nodes.iter().find(|node| node.file == file && (trimmed == node.instance_path
            || (single && node.instance_path != "/" && trimmed.ends_with(&node.instance_path))))
    }

    /// Resolve a component reference (e.g. `"U201"`, `"U301"`, `"R14"`) across the entire
    /// schematic hierarchy, honoring per-instance `(instances ...)` blocks on multi-instance sheets.
    pub fn resolve_reference(&self, reference: &str) -> Vec<SymbolInstanceLocation> {
        let mut out = Vec::new();
        for file in self.unique_files() {
            let Ok(root) = parse_sch_file(&file) else {
                continue;
            };
            let file_nodes: Vec<&SheetNode> = self.find_by_file(&file);
            for sym in root.all("symbol") {
                let sym_uuid = sym.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
                let default_unit = sym
                    .get("unit")
                    .and_then(|u| u.arg(0).parse::<u32>().ok())
                    .unwrap_or(1);

                let mut matched_from_instances = false;
                if let Some(instances) = sym.get("instances") {
                    for proj in instances.all("project") {
                        for p in proj.all("path") {
                            let p_str = p.arg(0);
                            let inst_ref = p.get("reference").map(|r| r.arg(0)).unwrap_or_default();
                            if inst_ref == reference {
                                let unit = p
                                    .get("unit")
                                    .and_then(|u| u.arg(0).parse::<u32>().ok())
                                    .unwrap_or(default_unit);
                                if let Some(node) = self.match_kicad_path(&p_str, &file) {
                                    out.push(SymbolInstanceLocation {
                                        reference: inst_ref,
                                        symbol_uuid: sym_uuid.clone(),
                                        sheet_file: file.clone(),
                                        instance_path: node.instance_path.clone(),
                                        sheet_name: node.name.clone(),
                                        unit,
                                    });
                                    matched_from_instances = true;
                                }
                            }
                        }
                    }
                }

                if !matched_from_instances {
                    let prop_ref = sheet_prop(sym, "Reference", "Reference");
                    if prop_ref == reference {
                        if let Some(node) = file_nodes.first() {
                            out.push(SymbolInstanceLocation {
                                reference: prop_ref,
                                symbol_uuid: sym_uuid,
                                sheet_file: file.clone(),
                                instance_path: node.instance_path.clone(),
                                sheet_name: node.name.clone(),
                                unit: default_unit,
                            });
                        }
                    }
                }
            }
        }
        out
    }

    /// Map every symbol UUID in `instance_path`'s `.kicad_sch` to its per-instance reference.
    pub fn refs_for_instance(&self, instance_path: &str) -> HashMap<String, String> {
        let mut map = HashMap::new();
        let Some(node) = self.find_by_path(instance_path) else {
            return map;
        };
        let Ok(root) = parse_sch_file(&node.file) else {
            return map;
        };
        let target_full = self.kicad_instance_path(node);
        let single = !self.nodes.iter().any(|n| n.depth == 0 && n.instance_path != "/");
        for sym in root.all("symbol") {
            let sym_uuid = sym.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
            if sym_uuid.is_empty() {
                continue;
            }
            let mut found = None;
            if let Some(instances) = sym.get("instances") {
                'outer: for proj in instances.all("project") {
                    for p in proj.all("path") {
                        let p_str = p.arg(0);
                        if p_str == target_full
                            || p_str == node.instance_path
                            || (single && node.instance_path != "/" && p_str.ends_with(&node.instance_path))
                        {
                            if let Some(r) = p.get("reference").map(|r| r.arg(0)) {
                                found = Some(r);
                                break 'outer;
                            }
                        }
                    }
                }
            }
            let reference = found.unwrap_or_else(|| sheet_prop(sym, "Reference", "Reference"));
            if !reference.is_empty() {
                map.insert(sym_uuid, reference);
            }
        }
        map
    }
}

/// Interactive schematic hierarchy navigation state.
#[derive(Debug, Clone)]
pub struct HierarchyNavState {
    pub tree: Option<HierarchyTree>,
    pub active_path: String,
    pub back_stack: Vec<String>,
    pub forward_stack: Vec<String>,
    pub sidebar_open: bool,
    pub filter: String,
    /// Files of sheets drawn here, which are made when the schematic is saved.
    pub new_files: Vec<PathBuf>,
    /// The trees of other schematics that are open here, as they were left.
    pub aside: Vec<Aside>,
}
/// The tree of a schematic that is not on screen, and where one was in it.
#[derive(Debug, Clone)]
pub struct Aside {
    pub tree: HierarchyTree,
    active_path: String,
    back_stack: Vec<String>,
    forward_stack: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Followed {
    /// The file is in the tree that was shown.
    Here,
    /// The tree that has the file is shown again. Its sheets may have changed since.
    Back,
    /// No tree has it, so none is shown.
    Nowhere,
}

impl Default for HierarchyNavState {
    fn default() -> Self {
        Self {
            tree: None,
            active_path: "/".to_string(),
            back_stack: Vec::new(),
            forward_stack: Vec::new(),
            sidebar_open: true,
            filter: String::new(),
            new_files: Vec::new(),
            aside: Vec::new(),
        }
    }
}

impl HierarchyNavState {
    pub fn load_root(&mut self, root_sch: &Path) -> Result<(), String> {
        self.show_tree(HierarchyTree::from_root(root_sch)?);
        Ok(())
    }
    /// Shows the first sheet of `tree`. The tree of another schematic is kept aside.
    pub fn show_tree(&mut self, tree: HierarchyTree) {
        self.put_aside();
        self.aside.retain(|a| a.tree.root_file != tree.root_file);
        self.tree = Some(tree);
    }
    fn put_aside(&mut self) {
        let (back_stack, forward_stack) = (std::mem::take(&mut self.back_stack), std::mem::take(&mut self.forward_stack));
        let active_path = std::mem::replace(&mut self.active_path, "/".to_string());
        if let Some(tree) = self.tree.take() {
            self.aside.push(Aside { tree, active_path, back_stack, forward_stack });
        }
    }
    fn take_back(&mut self, i: usize) {
        let next = self.aside.remove(i);
        self.put_aside();
        (self.tree, self.active_path) = (Some(next.tree), next.active_path);
        (self.back_stack, self.forward_stack) = (next.back_stack, next.forward_stack);
    }
    /// The tree of the schematic whose first sheet is `root`, at the sheet where one was in it.
    pub fn show_project(&mut self, root: &Path) -> Followed {
        let real = root.canonicalize().ok();
        let is = |t: &HierarchyTree| t.root_file == root || real.is_some() && t.root_file.canonicalize().ok() == real;
        if self.tree.as_ref().is_some_and(is) {
            return Followed::Here;
        }
        if let Some(i) = self.aside.iter().rposition(|a| is(&a.tree)) {
            self.take_back(i);
            return Followed::Back;
        }
        self.put_aside();
        Followed::Nowhere
    }
    /// The tree goes with the schematic on screen: that of `file`, by preference one that has it at
    /// `instance`, as two schematics can share a sheet.
    pub fn follow(&mut self, file: &Path, instance: Option<&str>) -> Followed {
        let has = |tree: &HierarchyTree, at: Option<&str>| tree.find_by_file(file).iter().any(|n| at.is_none_or(|i| n.instance_path == i));
        for at in [instance, None] {
            if self.tree.as_ref().is_some_and(|t| has(t, at)) {
                self.sync_open_file(file);
                return Followed::Here;
            }
            if let Some(i) = self.aside.iter().rposition(|a| has(&a.tree, at)) {
                self.take_back(i);
                self.sync_open_file(file);
                return Followed::Back;
            }
        }
        self.put_aside();
        Followed::Nowhere
    }
    /// The tree on screen and the others.
    pub fn trees(&self) -> impl Iterator<Item = &HierarchyTree> {
        self.tree.iter().chain(self.aside.iter().map(|a| &a.tree))
    }

    /// Sync active path when the user opens a `.kicad_sch` file directly (e.g. from project tree).
    pub fn sync_open_file(&mut self, file: &Path) {
        let Some(tree) = &self.tree else {
            return;
        };
        if tree
            .find_by_path(&self.active_path)
            .is_some_and(|n| n.file == file || file.canonicalize().is_ok_and(|f| f == n.canonical_file))
        {
            return;
        }
        if let Some(first) = tree.find_by_file(file).first() {
            self.active_path = first.instance_path.clone();
        }
    }

    pub fn active_node(&self) -> Option<&SheetNode> {
        self.tree.as_ref()?.find_by_path(&self.active_path)
    }

    /// The project of the sheet copy on screen, and KiCad's full path of it.
    pub fn active_instance(&self) -> Option<(String, String)> {
        let tree = self.tree.as_ref()?;
        let project = tree.root_file.file_stem()?.to_string_lossy().into_owned();
        Some((project, tree.kicad_instance_path(tree.find_by_path(&self.active_path)?)))
    }

    pub fn can_leave(&self) -> bool {
        self.active_node().is_some_and(|n| n.depth > 0)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back_stack.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward_stack.is_empty()
    }

    /// Navigate to a specific sheet instance path, returning the `.kicad_sch` file to open.
    pub fn enter_sheet(&mut self, instance_path: &str) -> Option<PathBuf> {
        let file = self.tree.as_ref()?.find_by_path(instance_path)?.file.clone();
        if self.active_path != instance_path {
            self.back_stack.push(self.active_path.clone());
            self.forward_stack.clear();
            self.active_path = instance_path.to_string();
        }
        Some(file)
    }

    /// Leave the current sub-sheet and return to its parent sheet (`Alt+Backspace`).
    pub fn leave_sheet(&mut self) -> Option<PathBuf> {
        let parent = self
            .tree
            .as_ref()?
            .parent_of(&self.active_path)?
            .instance_path
            .clone();
        self.enter_sheet(&parent)
    }

    pub fn go_back(&mut self) -> Option<PathBuf> {
        let prev = self.back_stack.pop()?;
        let file = self.tree.as_ref()?.find_by_path(&prev)?.file.clone();
        self.forward_stack.push(self.active_path.clone());
        self.active_path = prev;
        Some(file)
    }

    pub fn go_forward(&mut self) -> Option<PathBuf> {
        let next = self.forward_stack.pop()?;
        let file = self.tree.as_ref()?.find_by_path(&next)?.file.clone();
        self.back_stack.push(self.active_path.clone());
        self.active_path = next;
        Some(file)
    }
}

/// User actions emitted by the hierarchy breadcrumb bar and sheet tree sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HierarchyAction {
    NavigateTo {
        instance_path: String,
        file: PathBuf,
    },
    /// In a new pane.
    OpenBeside {
        instance_path: String,
        file: PathBuf,
    },
    /// Ask for the page of a sheet.
    EditPage {
        instance_path: String,
    },
    /// Ask to create a new top-level sheet in this project.
    AddTopSheet,
    LeaveSheet,
    GoBack,
    GoForward,
    ToggleSidebar,
    PlaceSheet,
    PlaceSheetPin,
}

pub type HierarchyCallback = Rc<dyn Fn(HierarchyAction, &mut Window, &mut App)>;

/// Render the compact 26px hierarchical breadcrumb bar above the schematic canvas.
pub fn render_breadcrumb_bar(
    state: &HierarchyNavState,
    theme: &Theme,
    on_action: &HierarchyCallback,
) -> impl IntoElement {
    breadcrumb_bar(state, theme, on_action, f32::INFINITY)
}

pub(crate) fn breadcrumb_bar(
    state: &HierarchyNavState,
    theme: &Theme,
    on_action: &HierarchyCallback,
    width: f32,
) -> impl IntoElement {
    let compact = width < 600.;
    let nav_btn = |img: Icon, label: &'static str, enabled: bool, action: HierarchyAction| {
        let cb = on_action.clone();
        let tint = if enabled { theme.text() } else { theme.faint() };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(3.0))
            .px(px(6.0))
            .py(px(2.0))
            .bg(if enabled { theme.raise() } else { theme.panel() })
            .border_1()
            .border_color(theme.line())
            .text_size(px(10.0))
            .text_color(tint)
            .when(enabled, |el| {
                el.cursor_pointer()
                    .hover(|s| s.bg(theme.hover()))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cb(action.clone(), window, cx);
                    })
            })
            .flex_shrink_0()
            .child(icon(img).size(px(12.0)).text_color(tint))
            .when(!label.is_empty(), |el| el.child(label))
    };

    let mut crumbs = div().min_w_0().overflow_hidden().flex().flex_row().items_center().gap_1();
    if let Some(tree) = &state.tree {
        let chain = tree.breadcrumbs(&state.active_path);
        for (idx, node) in chain.iter().enumerate() {
            if compact && idx + 1 < chain.len() { continue; }
            if idx > 0 && !compact {
                crumbs = crumbs.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme.faint())
                        .child("/"),
                );
            }
            let is_current = idx + 1 == chain.len();
            let instance_path = node.instance_path.clone();
            let file = node.file.clone();
            let cb = on_action.clone();
            let label = if node.page.is_empty() { node.name.clone() } else { format!("{} (p.{})", node.name, node.page) };
            crumbs = crumbs.child(
                div()
                    .id(("sheet-crumb", idx))
                    .min_w_0()
                    .truncate()
                    .tooltip(crate::ui::tooltip(label.clone(), None, *theme))
                    .px(px(5.0))
                    .py(px(1.0))
                    .cursor_pointer()
                    .bg(if is_current {
                        theme.active()
                    } else {
                        theme.panel()
                    })
                    .border_1()
                    .border_color(if is_current {
                        theme.accent()
                    } else {
                        theme.panel()
                    })
                    .text_size(px(11.0))
                    .text_color(if is_current {
                        theme.text()
                    } else {
                        theme.dim()
                    })
                    .hover(|s| s.bg(theme.hover()))
                    .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                        let (instance_path, file) = (instance_path.clone(), file.clone());
                        cb(if e.modifiers.secondary() { HierarchyAction::OpenBeside { instance_path, file } } else { HierarchyAction::NavigateTo { instance_path, file } }, window, cx);
                    })
                    .child(SharedString::from(label)),
            );
        }
    } else {
        crumbs = crumbs.child(
            div()
                .text_size(px(11.0))
                .text_color(theme.dim())
                .child("Root Schematic"),
        );
    }

    let sheet_count = state.tree.as_ref().map(|t| t.nodes.len()).unwrap_or(1);
    let pin_count = state.active_node().map(|n| n.pins.len()).unwrap_or(0);
    let cb_sheet = on_action.clone();
    let cb_pin = on_action.clone();

    div()
        .h(px(26.0))
        .flex_shrink_0()
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .px_2()
        .bg(theme.panel())
        .border_b_1()
        .border_color(theme.line())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .min_w_0()
                .gap_1()
                .child(nav_btn(
                    Icon::Hierarchy,
                    "Sheets",
                    true,
                    HierarchyAction::ToggleSidebar,
                ))
                .child(nav_btn(
                    Icon::ChevronLeft,
                    "",
                    state.can_go_back(),
                    HierarchyAction::GoBack,
                ))
                .child(nav_btn(
                    Icon::ChevronRight,
                    "",
                    state.can_go_forward(),
                    HierarchyAction::GoForward,
                ))
                .child(nav_btn(
                    Icon::SheetLeave,
                    "Up",
                    state.can_leave(),
                    HierarchyAction::LeaveSheet,
                ))
                .child(div().w(px(6.0)))
                .child(crumbs),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .flex_shrink_0()
                .gap_2()
                .when(width >= 720., |row| row.child(
                    div()
                        .text_size(px(10.0))
                        .text_color(theme.faint())
                        .child(SharedString::from(format!(
                            "{sheet_count} sheet{}",
                            if sheet_count == 1 { "" } else { "s" }
                        ))),
                ))
                .when(width >= 720. && pin_count > 0, |el| {
                    el.child(
                        div()
                            .text_size(px(10.0))
                            .text_color(theme.info())
                            .child(SharedString::from(format!("{pin_count} pins"))),
                    )
                })
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px(px(6.0))
                        .py(px(1.0))
                        .bg(theme.raise())
                        .border_1()
                        .border_color(theme.line())
                        .cursor_pointer()
                        .text_size(px(10.0))
                        .text_color(theme.dim())
                        .hover(|s| s.bg(theme.hover()).text_color(theme.text()))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cb_sheet(HierarchyAction::PlaceSheet, window, cx);
                        })
                        .id("hier-place-Sheet")
                        .tooltip(crate::ui::tooltip("Place Sheet", Some("S"), *theme))
                        .child(icon(Icon::Sheet).size(px(12.0)).text_color(theme.dim()))
                        .when(!compact, |d| d.child("Sheet (S)")),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .px(px(6.0))
                        .py(px(1.0))
                        .bg(theme.raise())
                        .border_1()
                        .border_color(theme.line())
                        .cursor_pointer()
                        .text_size(px(10.0))
                        .text_color(theme.dim())
                        .hover(|s| s.bg(theme.hover()).text_color(theme.text()))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cb_pin(HierarchyAction::PlaceSheetPin, window, cx);
                        })
                        .id("hier-place-SheetPin")
                        .tooltip(crate::ui::tooltip("Place Sheet Pin", None, *theme))
                        .child(icon(Icon::SheetPin).size(px(12.0)).text_color(theme.dim()))
                        .when(!compact, |d| d.child("Sheet Pin")),
                ),
        )
}

/// Render the collapsible left-side Sheet Hierarchy sidebar.
pub fn render_hierarchy_sidebar(
    state: &HierarchyNavState,
    theme: &Theme,
    on_action: &HierarchyCallback,
) -> impl IntoElement {
    let mut list = div()
        .id("schematic-hierarchy-tree-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .py_1();

    if let Some(tree) = &state.tree {
        let needle = state.filter.to_ascii_lowercase();
        for node in &tree.nodes {
            if !needle.is_empty()
                && !node.name.to_ascii_lowercase().contains(&needle)
                && !node
                    .file
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .contains(&needle)
            {
                continue;
            }
            let active = node.instance_path == state.active_path;
            let indent = (node.depth.min(8) as f32) * 12.0;
            let instance_path = node.instance_path.clone();
            let file = node.file.clone();
            let cb = on_action.clone();

            let new = node.missing && state.new_files.contains(&node.file);
            let lost = node.missing && !new;
            let badge = if new {
                "new".to_string()
            } else if node.missing {
                "missing".to_string()
            } else if node.looped {
                "loop".to_string()
            } else {
                format!("{}sym", node.symbol_count)
            };
            let page = (!lost && !node.looped).then(|| {
                let cb = on_action.clone();
                let instance_path = node.instance_path.clone();
                div()
                    .id(SharedString::from(format!("page-{instance_path}")))
                    .px_1()
                    .rounded_sm()
                    .text_size(px(9.0))
                    .text_color(theme.dim())
                    .hover(|s| s.bg(theme.line()).text_color(theme.text()))
                    .tooltip(crate::ui::tooltip("Change the page number", None, *theme))
                    .child(if node.page.is_empty() { "p.–".to_owned() } else { format!("p.{}", node.page) })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        cx.stop_propagation();
                        cb(HierarchyAction::EditPage { instance_path: instance_path.clone() }, window, cx);
                    })
            });

            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .pl(px(8.0 + indent))
                    .pr_2()
                    .py(px(3.0))
                    .cursor_pointer()
                    .bg(if active { theme.active() } else { theme.panel() })
                    .border_l_2()
                    .border_color(if active { theme.accent() } else { theme.panel() })
                    .hover(|s| s.bg(theme.hover()))
                    .on_mouse_down(MouseButton::Left, move |e, window, cx| {
                        let (instance_path, file) = (instance_path.clone(), file.clone());
                        cb(if e.modifiers.secondary() { HierarchyAction::OpenBeside { instance_path, file } } else { HierarchyAction::NavigateTo { instance_path, file } }, window, cx);
                    })
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_1()
                            .overflow_hidden()
                            .child(
                                icon(if node.depth == 0 {
                                    Icon::Schematic
                                } else {
                                    Icon::Sheet
                                })
                                .size(px(12.0))
                                .text_color(if active {
                                    theme.accent()
                                } else {
                                    theme.faint()
                                }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(if lost || node.looped {
                                        theme.danger()
                                    } else if active {
                                        theme.text()
                                    } else {
                                        theme.dim()
                                    })
                                    .child(SharedString::from(node.name.clone())),
                            ),
                    )
                    .child(div().flex().flex_none().items_center().children(page).child(
                        div()
                            .text_size(px(9.0))
                            .text_color(if lost || node.looped {
                                theme.danger()
                            } else {
                                theme.faint()
                            })
                            .child(SharedString::from(badge)),
                    )),
            );
        }
    } else {
        list = list.child(
            div()
                .px_2()
                .py_2()
                .text_size(px(11.0))
                .text_color(theme.faint())
                .child("No schematic hierarchy loaded."),
        );
    }

    let add_top_btn = state.tree.is_some().then(|| {
        let cb = on_action.clone();
        div()
            .id("hier-add-top-sheet")
            .px(px(5.0))
            .py(px(1.0))
            .bg(theme.panel())
            .border_1()
            .border_color(theme.line())
            .cursor_pointer()
            .text_size(px(10.0))
            .text_color(theme.dim())
            .hover(|s| s.bg(theme.hover()).text_color(theme.text()))
            .tooltip(crate::ui::tooltip("Add Top-Level Sheet", None, *theme))
            .child("+")
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                cb(HierarchyAction::AddTopSheet, window, cx);
            })
    });

    div()
        .w(px(216.0))
        .h_full()
        .flex()
        .flex_col()
        .bg(theme.panel())
        .border_r_1()
        .border_color(theme.line())
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_1()
                .px_2()
                .py(px(5.0))
                .bg(theme.raise())
                .border_b_1()
                .border_color(theme.line())
                .text_size(px(10.0))
                .text_color(theme.dim())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(icon(Icon::Hierarchy).size(px(12.0)).text_color(theme.dim()))
                        .child("SCHEMATIC HIERARCHY"),
                )
                .children(add_top_btn),
        )
        .child(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reused_child_project_does_not_shadow_root_sheet_variables() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("top.kicad_sch");
        let child = dir.path().join("child.kicad_sch");
        for (file, value) in [(&root, "root_blocks"), (&child, "unrelated")] {
            std::fs::write(file.with_extension("kicad_pro"), serde_json::json!({"text_variables":{"BLOCKS":value}}).to_string()).unwrap();
        }
        let paths = SheetPaths::for_ancestors(&[child, root]);
        assert_eq!(paths.resolve("${BLOCKS}/${PROJECTNAME}"), "root_blocks/top");
    }

    #[test]
    fn sheet_paths_use_root_variables_once_without_changing_stored_names() {
        let parse = |text| crate::editors::sexpr::parse(text).unwrap();
        let project = serde_json::json!({"text_variables":{"DIR":"sub","NEXT":"${DIR}"}});
        let lookup = SheetPaths::new(Path::new("v.kicad_sch"), &project);
        assert_eq!(lookup.resolve("${NEXT}/leaf"), "${DIR}/leaf");
        assert_eq!(lookup.resolve("${dir}/leaf"), "${dir}/leaf");
        assert_eq!(lookup.resolve("${KIPRJMOD}/leaf"), "${KIPRJMOD}/leaf");
        assert_eq!(lookup.resolve("sub/${X.kicad_sch"), "sub/${X.kicad_sch}");
        let root = parse(r#"(kicad_sch (uuid r)
            (sheet (uuid a) (property "Sheetfile" "${DIR}/mid.kicad_sch"))
            (sheet (uuid b) (property "Sheetfile" "${DIR}/mid.kicad_sch")))"#);
        let mut reads = vec![];
        let tree = HierarchyTree::read_tops(Path::new("v.kicad_sch"), Rc::new(root), Some(&project), &mut |file| {
            reads.push(file.to_owned());
            match file.to_string_lossy().replace('\\', "/").as_str() {
                "sub/mid.kicad_sch" => Ok(parse(r#"(kicad_sch (uuid m) (sheet (uuid c) (property "Sheetfile" "${PROJECTNAME}.kicad_sch")))"#)),
                "sub/v.kicad_sch" => Ok(parse("(kicad_sch (uuid l) (symbol (uuid s)))")),
                _ => Err("unknown file".into()),
            }
        }).unwrap();
        assert_eq!(tree.nodes.len(), 5);
        assert_eq!(reads.len(), 2);
        assert_eq!(tree.nodes[1].variable_file, "${DIR}/mid.kicad_sch");
        assert_eq!(tree.nodes.iter().map(|n| n.symbol_count).sum::<usize>(), 2);
    }

    #[test]
    fn sheet_paths_expand_clock_and_vcs_builtins_ahead_of_project_vars() {
        let dir = tempfile::tempdir().unwrap();
        let project = serde_json::json!({"text_variables":{
            "CURRENT_DATE": "wrong",
            "CURRENT_TIME_HH_MM_SS": "wrong",
            "CURRENT_TIME_LOCALE": "wrong",
            "VCSHASH": "wrong",
            "VCSSHORTHASH": "wrong",
        }});
        let root = dir.path().join("v.kicad_sch");
        let lookup = SheetPaths::new(&root, &project);
        assert_eq!(lookup.resolve("${CURRENT_DATE}.kicad_sch"), format!("{}.kicad_sch", crate::engine::today()));
        assert_ne!(lookup.resolve("${CURRENT_TIME_HH_MM_SS}"), "wrong");
        assert_ne!(lookup.resolve("${CURRENT_TIME_LOCALE}"), "wrong");
        assert_eq!(lookup.resolve("${VCSHASH}"), "no hash");
        assert_eq!(lookup.resolve("${VCSSHORTHASH}"), "no hash");

        let sha = "0123456789abcdef0123456789abcdef01234567";
        std::fs::create_dir_all(dir.path().join(".git/refs/heads")).unwrap();
        std::fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(dir.path().join(".git/refs/heads/main"), format!("{sha}\n")).unwrap();
        let lookup_git = SheetPaths::new(&root, &project);
        assert_eq!(lookup_git.resolve("${VCSHASH}"), sha);
        assert_eq!(lookup_git.resolve("${VCSSHORTHASH}"), &sha[..8]);
    }

    #[test]
    fn a_sheet_without_a_file_is_followed_when_it_can_be_read() {
        let tmp = tempfile::tempdir().unwrap();
        let sheet = |id: &str, file: &str| format!(r#"(kicad_sch (uuid "{id}") (sheet (uuid "s{id}") (property "Sheetname" "S") (property "Sheetfile" "{file}")))"#);
        let root = tmp.path().join("root.kicad_sch");
        std::fs::write(&root, sheet("r", "mid.kicad_sch")).unwrap();
        let (mid, leaf) = (tmp.path().join("mid.kicad_sch"), tmp.path().join("leaf.kicad_sch"));
        let live = sheet("m", "leaf.kicad_sch");
        let tree = HierarchyTree::read(&root, &mut |f| if f == mid { Ok(crate::editors::sexpr::parse(&live).unwrap()) } else { parse_sch_file(f) }).unwrap();
        let files = |t: &HierarchyTree| t.nodes.iter().map(|n| (n.file.clone(), n.missing)).collect::<Vec<_>>();
        assert_eq!(files(&tree), [(root.clone(), false), (mid.clone(), true), (leaf, true)]);
        // Nothing but the file to go by.
        assert_eq!(files(&HierarchyTree::from_root(&root).unwrap()), [(root, false), (mid, true)]);
    }
    /// Reading a project fills the store that trees are read from later.
    #[test]
    fn a_file_is_read_again_only_when_it_has_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let sheet = |id: &str, below: &str| format!(r#"(kicad_sch (uuid "{id}") (wire (uuid "w{id}")) {below})"#);
        let child = |file: &str| format!(r#"(sheet (uuid "s{file}") (property "Sheetname" "{file}") (property "Sheetfile" "{file}.kicad_sch"))"#);
        let at = |name: &str| tmp.path().join(name).with_extension("kicad_sch");
        std::fs::write(at("top"), sheet("t", &(child("a") + &child("b")))).unwrap();
        std::fs::write(at("a"), sheet("a", "")).unwrap();
        std::fs::write(at("b"), sheet("b", "")).unwrap();
        let read = || {
            let before = READ.get();
            let tree = HierarchyTree::from_root(&at("top")).unwrap();
            assert_eq!(tree.nodes, HierarchyTree::read(&at("top"), &mut |f| parse_sch_file(f)).unwrap().nodes);
            (READ.get() - before, tree.nodes.iter().map(|n| n.wire_count).sum::<usize>())
        };
        assert_eq!(read(), (3, 3));
        assert_eq!(read(), (0, 3));
        std::fs::write(at("b"), sheet("b", r#"(wire (uuid "new"))"#)).unwrap();
        assert_eq!(read(), (1, 4));
        // What is kept of an open sheet stays as it is.
        STUBS.with_borrow_mut(|all| all.get_mut(&at("a")).unwrap().0 = TextMark::Open(1, 1));
        assert_eq!(read(), (0, 4));
        assert!(STUBS.with_borrow(|all| matches!(all[&at("a")].0, TextMark::Open(1, 1))));
    }
    #[test]
    fn a_sheet_written_with_backslashes_is_found() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("sub/child.kicad_sch"), r#"(kicad_sch (uuid "c") (symbol (uuid "r1")))"#).unwrap();
        let root = dir.path().join("top.kicad_sch");
        std::fs::write(&root, r#"(kicad_sch (uuid "t") (sheet (at 0 0) (uuid "s") (property "SheetName" "One") (property "SheetFile" " sub\\child.kicad_sch ")))"#).unwrap();
        let tree = HierarchyTree::from_root(&root).unwrap();
        let node = &tree.nodes[1];
        assert_eq!((node.name.as_str(), node.missing, node.symbol_count, node.variable_file.as_str()), ("One", false, 1, "sub/child.kicad_sch"));
    }

    #[test]
    fn distinct_top_sheets_keep_their_own_paths_and_pages() {
        let dir = tempfile::tempdir().unwrap();
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        std::fs::File::create(&second).unwrap();
        std::fs::File::create(&first).unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let tops = [
            serde_json::json!({"filename":"sub/../first", "uuid":"a", "name":"One"}),
            serde_json::json!({"filename":"sub\\..\\second", "uuid":"b", "name":"Two"}),
        ];
        let screen = sexpr::parse("(kicad_sch (uuid screen) (sheet_instances (path \"/\" (page 1))))").unwrap();
        for (project, expected) in [
            (serde_json::json!({"meta":{"version":1}}), "first"),
            (serde_json::json!({}), "Root"),
            (serde_json::json!({"schematic":{"top_level_sheets":[{"filename":"first","name":"A{slash}B"}]}}), "A/B"),
        ] {
            let tree = HierarchyTree::read_tops(&first, Rc::new(screen.clone()), Some(&project), &mut |_| unreachable!()).unwrap();
            assert_eq!(tree.nodes[0].variable_name, expected);
            assert_eq!(tree.name_path("/"), "/");
        }
        let single = serde_json::json!({"schematic":{"top_level_sheets":[tops[0]]}});
        let one = HierarchyTree::read_tops(&first, Rc::new(screen.clone()), Some(&single), &mut |_| unreachable!()).unwrap();
        assert_eq!(one.nodes[0].name, "first");
        assert_eq!(one.nodes[0].variable_name, "One");
        assert_eq!(one.nodes[0].variable_file, "first");
        let project = serde_json::json!({"schematic":{"top_level_sheets":tops}});
        let tree = HierarchyTree::read_tops(&first, Rc::new(screen.clone()), Some(&project), &mut |f| {
            assert_eq!(f.canonicalize().unwrap(), second.canonicalize().unwrap());
            Ok(screen.clone())
        }).unwrap();
        assert_eq!(tree.count(), 2);
        assert_eq!(tree.nodes[0].file, first);
        assert_eq!(tree.kicad_instance_path(&tree.nodes[0]), "/a");
        assert_eq!(tree.nodes[1].page, "2");
        assert_eq!(tree.nodes[1].name, "Two");
        assert_eq!(tree.kicad_instance_path(&tree.nodes[1]), "/b");
        for node in &tree.nodes {
            assert_eq!(node.board_path(), "");
            assert!(tree.parent_of(&node.instance_path).is_none());
            assert!(tree.children_of(&node.instance_path).is_empty());
        }
    }

    fn write_tmp(dir: &Path, name: &str, body: &str) -> PathBuf {
        let p = dir.join(name);
        std::fs::write(&p, body).unwrap();
        p
    }

    #[test]
    fn hierarchy_tree_tracks_multi_instance_sheets_and_navigation() {
        let dir = std::env::temp_dir().join(format!(
            "kicad_blood_hier_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let _child = write_tmp(
            &dir,
            "channel.kicad_sch",
            r#"(kicad_sch (version 20261130) (uuid "child-root")
  (symbol (lib_id "Device:R") (at 10 10 0) (uuid "r1"))
  (wire (pts (xy 0 0) (xy 10 0)) (uuid "w1"))
)"#,
        );
        let root = write_tmp(
            &dir,
            "top.kicad_sch",
            r#"(kicad_sch (version 20261130) (uuid "top-root")
  (sheet (at 20 20) (size 30 20) (uuid "ch1-uuid")
    (property "Sheetname" "Channel 1" (at 20 19 0))
    (property "Sheetfile" "channel.kicad_sch" (at 20 41 0))
    (pin "VIN" input (at 20 25 180) (uuid "p1"))
    (instances (project "demo" (path "/top-root" (page "2"))))
  )
  (sheet (at 60 20) (size 30 20) (uuid "ch2-uuid")
    (property "Sheetname" "Channel 2" (at 60 19 0))
    (property "Sheetfile" "channel.kicad_sch" (at 60 41 0))
    (pin "VIN" input (at 60 25 180) (uuid "p2"))
    (instances (project "demo" (path "/top-root" (page "3"))))
  )
)"#,
        );

        let mut nav = HierarchyNavState::default();
        nav.load_root(&root).unwrap();
        let tree = nav.tree.as_mut().unwrap();
        assert_eq!(tree.nodes.len(), 3);
        assert_eq!(tree.unique_files().len(), 2);
        assert_eq!(tree.children_of("/").len(), 2);
        assert_eq!(tree.name_path("/"), "/");
        assert_eq!(tree.nodes[1].name, "Channel 1");
        assert_eq!(tree.nodes[1].pins.len(), 1);
        assert_eq!(tree.nodes[1].symbol_count, 1);
        tree.update_counts(&dir.join("channel.kicad_sch"), 4, 7);
        assert_eq!((tree.nodes[0].symbol_count, tree.nodes[0].wire_count), (0, 0));
        assert_eq!((tree.nodes[1].symbol_count, tree.nodes[1].wire_count), (4, 7));
        assert_eq!((tree.nodes[2].symbol_count, tree.nodes[2].wire_count), (4, 7));

        // Mixed-path alias (`channel.kicad_sch` and `sub/../channel.kicad_sch`) updates both nodes.
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        let alias_root = dir.join("alias.kicad_sch");
        std::fs::write(
            &alias_root,
            r#"(kicad_sch (version 20261130) (uuid "alias-root")
  (sheet (at 20 20) (size 30 20) (uuid "a1")
    (property "Sheetname" "Direct" (at 20 19 0))
    (property "Sheetfile" "channel.kicad_sch" (at 20 41 0))
    (instances (project "alias" (path "/alias-root" (page "2"))))
  )
  (sheet (at 60 20) (size 30 20) (uuid "a2")
    (property "Sheetname" "Aliased" (at 60 19 0))
    (property "Sheetfile" "sub/../channel.kicad_sch" (at 60 41 0))
    (instances (project "alias" (path "/alias-root" (page "3"))))
  )
)"#,
        ).unwrap();
        let mut alias_tree = HierarchyTree::from_root(&alias_root).unwrap();
        alias_tree.update_counts(&dir.join("channel.kicad_sch"), 9, 3);
        assert_eq!((alias_tree.nodes[1].symbol_count, alias_tree.nodes[1].wire_count), (9, 3));
        assert_eq!((alias_tree.nodes[2].symbol_count, alias_tree.nodes[2].wire_count), (9, 3));
        alias_tree.update_counts(&dir.join("sub/../channel.kicad_sch"), 5, 2);
        assert_eq!((alias_tree.nodes[1].symbol_count, alias_tree.nodes[1].wire_count), (5, 2));
        assert_eq!((alias_tree.nodes[2].symbol_count, alias_tree.nodes[2].wire_count), (5, 2));

        // The editor opens a normalized path even when the hierarchy
        // entered a specific instance via a different spelling.
        let direct = dir.join("channel.kicad_sch");
        let other = dir.join("sub/../sub/../channel.kicad_sch");
        assert_eq!(alias_tree.find_by_file(&direct).len(), 1);
        assert_eq!(alias_tree.find_by_file(&other).len(), 2);
        let mut copies = HierarchyNavState::default();
        copies.tree = Some(alias_tree);
        copies.enter_sheet("/a2").unwrap();
        copies.sync_open_file(&direct);
        assert_eq!(copies.active_path, "/a2");
        copies.sync_open_file(&other);
        assert_eq!(copies.active_path, "/a2");
        copies.sync_open_file(&alias_root);
        assert_eq!(copies.active_path, "/");
        copies.sync_open_file(&other);
        assert_eq!(copies.active_path, "/a1");

        // Another schematic beside it: each has its own tree, and comes back where it was left.
        let own_root = nav.tree.as_ref().unwrap().root_file.clone();
        let mut two = nav.clone();
        two.enter_sheet("/ch1-uuid").unwrap();
        two.load_root(&alias_root).unwrap();
        assert_eq!((two.tree.as_ref().unwrap().root_file.clone(), two.active_path.as_str(), two.can_go_back()), (alias_root.clone(), "/", false));
        assert_eq!(two.trees().count(), 2);
        // The sheet they share is that of the tree on screen, unless the other's copy is asked for.
        assert_eq!(two.follow(&direct, None), Followed::Here);
        assert_eq!(two.follow(&direct, Some("/ch1-uuid")), Followed::Back);
        assert_eq!((two.tree.as_ref().unwrap().root_file.clone(), two.active_path.as_str(), two.can_go_back()), (own_root.clone(), "/ch1-uuid", true));
        assert_eq!(two.follow(&alias_root, None), Followed::Back);
        assert_eq!(two.tree.as_ref().unwrap().root_file, alias_root);
        assert_eq!(two.follow(&own_root, Some("/")), Followed::Back);
        assert_eq!(two.active_path, "/");
        // Choosing a project keeps the sheet one is at, also when it is the one shown already.
        two.enter_sheet("/ch1-uuid").unwrap();
        assert_eq!((two.show_project(&own_root), two.active_path.as_str()), (Followed::Here, "/ch1-uuid"));
        assert_eq!((two.show_project(&dir.join("sub/../alias.kicad_sch")), two.active_path.as_str()), (Followed::Back, "/"));
        assert_eq!((two.show_project(&own_root), two.active_path.as_str()), (Followed::Back, "/ch1-uuid"));
        // A sheet inside of the one shown is not its project.
        assert_eq!(two.show_project(&direct), Followed::Nowhere);
        assert_eq!(two.follow(&own_root, Some("/")), Followed::Back);
        // One that no tree has shows none, rather than that of another.
        assert_eq!(two.follow(&dir.join("other.kicad_sch"), None), Followed::Nowhere);
        assert!(two.tree.is_none() && two.trees().count() == 2 && two.active_instance().is_none());
        assert_eq!(two.follow(&own_root, None), Followed::Back);
        // The same schematic read again does not become a second one.
        two.load_root(&own_root).unwrap();
        assert_eq!(two.trees().count(), 2);

        let ch1_file = nav.enter_sheet("/ch1-uuid").unwrap();
        assert_eq!(ch1_file, dir.join("channel.kicad_sch"));
        assert_eq!(nav.tree.as_ref().unwrap().breadcrumbs(&nav.active_path).len(), 2);
        assert!(nav.can_leave());
        assert!(nav.can_go_back());

        let back_root = nav.leave_sheet().unwrap();
        assert_eq!(back_root, root);
        assert!(!nav.can_leave());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn multi_instance_sheets_resolve_per_instance_references() {
        let dir = std::env::temp_dir().join(format!(
            "kicad_blood_hier_inst_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let _child = write_tmp(
            &dir,
            "channel.kicad_sch",
            r#"(kicad_sch (version 20261130) (uuid "child-root")
  (symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (uuid "sym-r-ch")
    (property "Reference" "R201" (at 10 10 0))
    (instances
      (project "qpp"
        (path "/top-root/ch1-uuid" (reference "R201") (unit 1))
        (path "/top-root/ch2-uuid" (reference "R301") (unit 1))
      )
    )
  )
)"#,
        );
        let root = write_tmp(
            &dir,
            "top.kicad_sch",
            r#"(kicad_sch (version 20261130) (uuid "top-root")
  (sheet (at 20 20) (size 30 20) (uuid "ch1-uuid")
    (property "Sheetname" "Channel 1" (at 20 19 0))
    (property "Sheetfile" "channel.kicad_sch" (at 20 41 0))
  )
  (sheet (at 60 20) (size 30 20) (uuid "ch2-uuid")
    (property "Sheetname" "Channel 2" (at 60 19 0))
    (property "Sheetfile" "channel.kicad_sch" (at 60 41 0))
  )
)"#,
        );

        let tree = HierarchyTree::from_root(&root).unwrap();
        let r201 = tree.resolve_reference("R201");
        assert_eq!(r201.len(), 1);
        assert_eq!(r201[0].instance_path, "/ch1-uuid");
        assert_eq!(r201[0].sheet_name, "Channel 1");
        assert_eq!(r201[0].symbol_uuid, "sym-r-ch");

        let r301 = tree.resolve_reference("R301");
        assert_eq!(r301.len(), 1);
        assert_eq!(r301[0].instance_path, "/ch2-uuid");
        assert_eq!(r301[0].sheet_name, "Channel 2");

        let ch2_refs = tree.refs_for_instance("/ch2-uuid");
        assert_eq!(ch2_refs.get("sym-r-ch").map(String::as_str), Some("R301"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pages_follow_kicads_rule() {
        let dir = std::env::temp_dir().join(format!("kicad_blood_pages_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // Two copies of a sheet that itself has one inside, which has a page in each copy.
        write_tmp(&dir, "inner.kicad_sch", "(kicad_sch)");
        write_tmp(
            &dir,
            "mid.kicad_sch",
            r#"(kicad_sch (sheet (at 1 1) (uuid "i") (property "Sheetname" "In") (property "Sheetfile" "inner.kicad_sch")
                (instances (project "t" (path "/r/b" (page "B2")) (path "/r/a" (page "4"))))))"#,
        );
        let sheet = |id: &str, x: f64, page: &str| {
            let page = if page.is_empty() { String::new() } else { format!(r#"(instances (project "t" (path "/r" (page "{page}"))))"#) };
            format!(r#"(sheet (at {x} 5) (uuid "{id}") (property "Sheetname" "{id}") (property "Sheetfile" "mid.kicad_sch") {page})"#)
        };
        let pages = |sheets: String, end: &str| {
            let root = write_tmp(&dir, "t.kicad_sch", &format!(r#"(kicad_sch (uuid "r") {sheets} {end})"#));
            let tree = HierarchyTree::from_root(&root).unwrap();
            tree.nodes.iter().map(|n| format!("{}={}", n.instance_path, n.page)).collect::<Vec<_>>().join(" ")
        };
        assert_eq!(pages(sheet("b", 9., "3") + &sheet("a", 1., "10"), ""), "/=1 /b=3 /b/i=B2 /a=10 /a/i=4");
        // The left one keeps the number they share. One empty page stays, and comes last.
        assert_eq!(pages(sheet("b", 9., "3") + &sheet("a", 1., "3"), ""), "/=1 /b=2 /b/i=B2 /a=3 /a/i=4");
        assert_eq!(pages(sheet("b", 9., "2") + &sheet("a", 1., ""), ""), "/=1 /b=2 /b/i=B2 /a= /a/i=4");
        // Of two pages that are there twice, the lower one is put right first.
        let twice = r#"(sheet (at 5 5) (uuid "c") (property "Sheetname" "c") (property "Sheetfile" "x.kicad_sch") (instances (project "t" (path "/r" (page "4")))))"#;
        assert_eq!(pages(sheet("b", 9., "2") + &sheet("a", 8., "2") + twice, ""), "/=1 /a=2 /a/i=5 /b=3 /b/i=B2 /c=4");
        let old = r#"(sheet_instances (path "/" (page "7")) (path "/a/" (page "8")))"#;
        assert_eq!(pages(sheet("b", 9., "2") + &sheet("a", 1., ""), old), "/=7 /b=2 /b/i=B2 /a=8 /a/i=4");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_is_written_for_one_copy() {
        let sheet = sexpr::parse(r#"(sheet (uuid "s") (instances (project "t" (path "/r/a" (page "2")) (path "/r/b" (page "3")))))"#).unwrap();
        let next = with_page(&sheet, "t", "/r/b", "9");
        assert_eq!([sheet_page(&next, "/r/a"), sheet_page(&next, "/r/b")].map(Option::unwrap), ["2", "9"]);
        let next = with_page(&next, "u", "/q", "C");
        assert_eq!([sheet_page(&next, "/r/b"), sheet_page(&next, "/q")].map(Option::unwrap), ["9", "C"]);
        assert_eq!(sheet_page(&with_page(&sexpr::parse("(sheet)").unwrap(), "t", "/r", "5"), "/r").unwrap(), "5");
    }

    /// Prints where each sheet of KICAD_TEST_FILE is, and its page.
    #[test]
    #[ignore = "KICAD_TEST_FILE"]
    fn pages_as_shown() {
        let tree = HierarchyTree::from_root(std::env::var_os("KICAD_TEST_FILE").unwrap().as_ref()).unwrap();
        for n in tree.nodes.iter().filter(|n| !n.looped) {
            println!("PAGE {}|{}/{}", tree.name_path(&n.instance_path), n.page, tree.count());
        }
    }
}

#[test]
#[ignore = "KICAD_TEST_FILE pointing to KiCad issue23403.kicad_sch"]
fn separate_project_roots_share_a_child() {
    let mut nav = HierarchyNavState::default();
    nav.load_root(Path::new(&std::env::var_os("KICAD_TEST_FILE").unwrap())).unwrap();
    let tree = nav.tree.as_ref().unwrap();
    assert_eq!(tree.count(), 4);
    assert_eq!(tree.unique_files().len(), 3);
    let roots = tree.nodes.iter().filter(|n| n.depth == 0).collect::<Vec<_>>();
    assert_eq!(roots.len(), 2);
    assert_eq!(tree.children_of("/").len(), 1);
    let second = roots[1].instance_path.clone();
    let children = tree.children_of(&second);
    assert_eq!(children.len(), 1);
    let child = children[0];
    assert_eq!(child.file, tree.children_of("/")[0].file);
    assert_eq!(tree.name_path("/"), "/Root/");
    assert_eq!(tree.name_path(&tree.children_of("/")[0].instance_path), "/Root/shared1/");
    assert_eq!(tree.name_path(&second), "/top_level_sheet_1/");
    assert_eq!(tree.name_path(&child.instance_path), "/top_level_sheet_1/shared1/");
    assert_eq!(tree.breadcrumbs(&child.instance_path).len(), 2);
    assert_eq!(tree.resolve_reference("C1")[0].instance_path, child.instance_path);
    assert_eq!(tree.kicad_instance_path(child), "/ccc7e5dc-77b6-4792-b9b6-8eaa039374d5/721e2e69-2870-4f3f-9d5a-3b28fa2c5f6b");
    assert_eq!(child.page, "4");
    assert_eq!(child.board_path(), "/721e2e69-2870-4f3f-9d5a-3b28fa2c5f6b");
    let path = child.instance_path.clone();
    nav.enter_sheet(&path).unwrap();
    nav.leave_sheet().unwrap();
    assert_eq!(nav.active_path, second);
    assert_eq!(nav.active_node().unwrap().page, "3");
    assert!(!nav.can_leave());
    nav.go_back().unwrap();
    assert_eq!(nav.active_path, path);
    // The board is that of the first root, also for the other's copy of the shared sheet.
    let root = nav.tree.as_ref().unwrap().root_file.clone();
    assert_eq!((nav.show_project(&root), nav.active_path.as_str()), (Followed::Here, path.as_str()));
    nav.sync_open_file(&root.with_file_name("shared1.kicad_sch"));
    assert_eq!(nav.active_path, path);
}
