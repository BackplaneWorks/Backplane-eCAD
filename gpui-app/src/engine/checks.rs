//! Rule checks on the live document. Blood runs the ERC; a CLI runs the DRC, and the ERC whenever Blood could
//! not apply every rule, on a snapshot: that of the KiCad that Backplane installed, else `blood-kicad-cli`.
//! Without either the engine in this process does both, so that no KiCad has to be installed. See `checkers`.
use crate::editors::schematic_hierarchy::top_sheet_file;
use super::*;
use crate::editors::symbol_browser::{HostPlatform, managed_cli, managed_runtimes};
use crate::editors::{library::uuid, sexpr::parse};
use crate::nng::progress::{self, Stop};
use serde_json::json;
use std::{collections::HashSet, path::Component, process::Command};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

// Preserve sheet-relative file names. A missing dependency must fail the
// check, rather than quietly reducing the number of sheets checked.
// KiCad 10.99 requires the hierarchy root. Resolve it from the sheet's
// instance path and verify that a dependency actually uses this live sheet.
pub(crate) fn root_sheet(path: &Path, text: &str) -> Result<PathBuf, String> {
    let tree = parse(text).map_err(|e| e.to_string())?;
    root_from_tree(path, &tree, None, None)
}

/// A part keeps its place in every project that its sheet was ever in, so the first of them may be
/// one that is no more. The root that has the sheet in it counts before one that only bears the name.
/// `shown` is the project and place of the copy that is open: two projects may share a sheet.
pub(super) fn root_from_tree(path: &Path, tree: &crate::editors::sexpr::Sexpr, shown: Option<(String, String)>, project_dir: Option<&Path>) -> Result<PathBuf, String> {
    let id = tree.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
    let mut next_best = None;
    let mut registered = HashMap::new();
    let mut roots: HashMap<PathBuf, Option<(String, HashSet<String>)>> = HashMap::new();
    let mut seen = HashSet::new();
    let mut any = false;
    let projects = tree.items().iter().filter_map(|n| n.get("instances")).flat_map(|i| i.all("project"));
    let places = projects.flat_map(|p| p.all("path").map(move |at| (p.arg(0), at.arg(0))));
    for (project, place) in shown.into_iter().chain(places) {
        any = true;
        let mut steps = place.split('/').skip(1).map(str::to_owned);
        let (root_id, inside) = (steps.next().unwrap_or_default(), steps.next().unwrap_or_default());
        if !seen.insert((project.clone(), root_id.clone(), inside.clone())) {
            continue;
        }
        if root_id.is_empty() || root_id == id {
            // It was opened on its own at least once. With a project beside it, it is one.
            if path.with_extension("kicad_pro").is_file() {
                return Ok(path.to_owned());
            }
            next_best.get_or_insert_with(|| path.to_owned());
            // A secondary top sheet may use its own screen UUID as well.
            if root_id.is_empty() {
                continue;
            }
        }
        if project.is_empty() || project.contains(['/', '\\']) {
            continue;
        }
        // A shared child can be outside the project directory. Check the displayed
        // hierarchy first, still verifying its root and first sheet UUIDs.
        for base in project_dir.into_iter().chain(path.ancestors().skip(1).take(12)) {
            let root = base.join(format!("{project}.kicad_sch"));
            if root == path || !root.is_file() {
                continue;
            }
            if !roots.contains_key(&root) {
                let raw = fs::read_to_string(&root).map_err(|e| e.to_string())?;
                let word = |n: &crate::editors::sexpr::Sexpr| n.get("uuid").map(|u| u.arg(0));
                roots.insert(root.clone(), parse(&raw).ok().and_then(|n| Some((word(&n)?, n.all("sheet").filter_map(word).collect()))));
            }
            // A registered top sheet can have a different instance UUID from
            // its screen. Verify both the full instance path and actual file,
            // since old projects can leave their instances in the same file.
            if roots[&root].as_ref().is_some_and(|r| r.0 != root_id || inside.is_empty()) {
                let hierarchy = registered.entry(root.clone()).or_insert_with(|| {
                    let settings = fs::read(root.with_extension("kicad_pro")).ok()?;
                    let settings: serde_json::Value = super::jsonc::parse(&settings).ok()?;
                    settings["schematic"]["top_level_sheets"].as_array()?.first()?;
                    crate::editors::schematic_hierarchy::HierarchyTree::from_root(&root).ok()
                });
                if let Some(h) = hierarchy
                    && h.nodes.iter().any(|n| h.kicad_instance_path(n) == place
                        && (n.file == path || n.file.canonicalize().is_ok_and(|f| Some(f) == path.canonicalize().ok())))
                {
                    return Ok(root);
                }
            }
            if let Some((_, sheets)) = roots[&root].as_ref().filter(|r| r.0 == root_id) {
                if sheets.contains(&inside) || open_with_sheet(&root, &inside) {
                    return Ok(root);
                }
                next_best.get_or_insert(root);
                break;
            }
        }
    }
    if !any {
        return Ok(adjacent_top_project(path).unwrap_or_else(|| path.to_owned()));
    }
    next_best.ok_or_else(|| format!("Cannot locate root schematic for {}", path.display()))
}

/// Whether the schematic at `root` is open and has the sheet `id`, which may not be saved yet.
fn open_with_sheet(root: &Path, id: &str) -> bool {
    super::opened_at(root, |o| o.origin.upgrade()).is_some()
        && super::text_of(root).ok().and_then(|t| parse(&t).ok()).is_some_and(|n| n.all("sheet").any(|s| s.get("uuid").is_some_and(|u| u.arg(0) == id)))
}

// A top sheet with only drawings has no symbol or sheet instances. Look
// beside it for an explicit registration, never guessing from a project name
// alone. A same-stem project takes precedence even if another one shares it.
fn adjacent_top_project(sheet: &Path) -> Option<PathBuf> {
    if sheet.with_extension("kicad_pro").is_file() {
        return None;
    }
    let dir = sheet.parent()?;
    let entries = fs::read_dir(if dir.as_os_str().is_empty() { Path::new(".") } else { dir }).ok()?;
    let candidates = entries.flatten().filter_map(|entry| {
        let project = dir.join(entry.file_name());
        if project.extension()? != "kicad_pro" || !project.is_file() {
            return None;
        }
        let root = project.with_extension("kicad_sch");
        if !root.is_file() {
            return None;
        }
        let settings = super::jsonc::parse(&fs::read(project).ok()?).ok()?;
        Some((root, settings))
    });
    unique_top_project(sheet, candidates)
}

fn unique_top_project(
    sheet: &Path,
    candidates: impl IntoIterator<Item = (PathBuf, serde_json::Value)>,
) -> Option<PathBuf> {
    let canonical = sheet.canonicalize().ok();
    let mut matches = candidates.into_iter().filter_map(|(root, settings)| {
        let tops = settings["schematic"]["top_level_sheets"].as_array()?;
        let dir = root.parent()?;
        tops.iter().any(|top| top_sheet_file(top)
            .is_some_and(|file| {
                let listed = dir.join(file);
                listed == sheet || canonical.as_ref().is_some_and(|target| {
                    listed.canonicalize().as_ref().ok() == Some(target)
                })
            })).then_some(root)
    });
    let only = matches.next()?;
    matches.next().is_none().then_some(only)
}

#[test]
fn drawing_only_sheet_requires_unambiguous_registration() {
    let sheet = Path::new("demo/cover.kicad_sch");
    let candidate = |stem: &str, file: &str| (
        PathBuf::from(format!("demo/{stem}.kicad_sch")),
        json!({"schematic": {"top_level_sheets": [{"filename": file}]}}),
    );
    let first = candidate("first", "./cover.kicad_sch");
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    fs::create_dir(dir.join("sub")).unwrap();
    let cover = dir.join("cover");
    fs::File::create(&cover).unwrap();
    let project = dir.join("first.kicad_sch");
    let alias = (project.clone(), candidate("first", "sub/../cover").1);
    assert_eq!(unique_top_project(&cover, [alias]), Some(project));
    let second = candidate("second", ".\\\\cover.kicad_sch");
    let unrelated = candidate("other", "elsewhere/cover.kicad_sch");
    assert_eq!(unique_top_project(sheet, [unrelated.clone()]), None);
    assert_eq!(unique_top_project(sheet, [unrelated, first.clone()]), Some(first.0.clone()));
    assert_eq!(unique_top_project(sheet, [first, second]), None);
}

#[test]
fn a_sheet_is_in_the_project_that_has_it() {
    let dir = std::env::temp_dir().join(format!("kb-roots-{}", std::process::id()));
    let _gone = Scratch(dir.clone());
    fs::create_dir_all(&dir).unwrap();
    let sheet = dir.join("sub.kicad_sch");
    let used = |all: &[(&str, &str)]| {
        let all: String = all.iter().map(|(name, at)| format!(r#"(project "{name}" (path "{at}" (reference "R1") (unit 1)))"#)).collect();
        root_sheet(&sheet, &format!(r#"(kicad_sch (uuid "s") (symbol (uuid "p") (instances {all})))"#))
    };
    fs::write(dir.join("main.kicad_sch"), r#"(kicad_sch (uuid "m") (sheet (uuid "in")))"#).unwrap();
    let main = Ok(dir.join("main.kicad_sch"));
    // What is left from other projects comes first.
    assert_eq!(used(&[("sub", "/s"), ("gone", "/g/x"), ("", "/"), ("main", "/m/in")]), main);
    // Of two projects that share it, the one it is shown in.
    fs::write(dir.join("other.kicad_sch"), r#"(kicad_sch (uuid "o") (sheet (uuid "in2")))"#).unwrap();
    let both = parse(r#"(kicad_sch (uuid "s") (symbol (instances (project "main" (path "/m/in")) (project "other" (path "/o/in2")))))"#).unwrap();
    assert_eq!(root_from_tree(&sheet, &both, None, None), main);
    assert_eq!(root_from_tree(&sheet, &both, Some(("other".into(), "/o/in2".into())), None), Ok(dir.join("other.kicad_sch")));
    let sibling = dir.with_file_name(format!("kb-shared-{}", std::process::id())).join("sub.kicad_sch");
    assert_eq!(root_from_tree(&sibling, &both, Some(("other".into(), "/o/in2".into())), Some(&dir)), Ok(dir.join("other.kicad_sch")));
    let whose = |name: &str, place: &str| project_of(Some((name.into(), place.into())));
    assert_eq!(whose("main", "/m/in"), whose("main", "/m/again"));
    assert_ne!(whose("main", "/m/in"), whose("other", "/o/in2"));
    // Nothing better is known.
    assert_eq!(used(&[("main", "/m/old")]), main);
    assert_eq!(used(&[("sub", "/s"), ("main", "/m/old")]), Ok(sheet.clone()));
    assert_eq!(used(&[]), Ok(sheet.clone()));
    assert!(used(&[("gone", "/g/x")]).is_err());
    fs::write(dir.join("sub.kicad_pro"), "{}").unwrap();
    assert_eq!(used(&[("sub", "/s"), ("main", "/m/in")]), Ok(sheet.clone()));
}

// Mirror the volume-relative path under scratch. Every referenced sheet keeps
// its relative location, including siblings reached via one or more parent steps.
fn snapshot_path(scratch: &Path, source: &Path) -> Result<PathBuf, String> {
    let mut relative = PathBuf::new();
    for component in source.components() {
        match component {
            Component::Normal(part) => relative.push(part),
            Component::ParentDir => {
                if !relative.pop() {
                    return Err("Sheet path climbs above the volume root".into());
                }
            }
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    if !relative.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err("Invalid relative sheet path".into());
    }
    Ok(scratch.join(relative))
}

#[test]
fn snapshot_preserves_sibling_paths_inside_scratch() {
    let dst = Path::new("snapshot");
    let root = snapshot_path(dst, Path::new("work/design/project")).unwrap();
    let child = snapshot_path(dst, Path::new("work/design/project/../../shared/sub.kicad_sch")).unwrap();
    assert_eq!(root.parent().unwrap().parent().unwrap().join("shared/sub.kicad_sch"), child);
    assert!(snapshot_path(dst, Path::new("work/../../outside")).is_err());
}

#[test]
fn sibling_snapshot_uses_the_live_copy() {
    let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample");
    let base = super::agents::canonical_path(&sample.join("carrier")).unwrap();
    let live = super::agents::canonical_path(&sample.join("daughter/daughter.kicad_sch")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = r#"(kicad_sch (sheet (property "Sheetfile" "../daughter/daughter.kicad_sch")))"#;
    let mut state = WalkState::default();
    let text = fs::read_to_string(&live).unwrap() + "\n";
    sheets((&live, &text), &HashMap::new(), &mut state, &base, temp.path(), root).unwrap();
    assert!(state.seen.contains(&live));
    let staged = snapshot_path(temp.path(), &live).unwrap();
    assert_eq!(fs::read_to_string(staged).unwrap(), text);
}

#[test]
#[ignore = "requires KICAD_TEST_SHARED pointing to KiCad shared_by_multiple_projects and KiCad CLI"]
fn erc_on_a_shared_project() {
    let sample = PathBuf::from(std::env::var_os("KICAD_TEST_SHARED").unwrap());
    let path = sample.join("project_a/project_a.kicad_sch");
    let report = Check {
        text: fs::read_to_string(&path).unwrap(),
        path,
        revision: 0,
        shown: Some(("project_b".into(), "/b3f257ad-640c-4beb-bc70-dea79d3e6f3f/03fd8cff-6eb0-4392-9ef3-50dc68f78e90".into())),
        project_dir: Some(sample.join("project_b")),
        parity: false,
        open_sheets: HashMap::new(),
        open_stamps: HashMap::new(),
    }.run().unwrap();
    assert!(!report.root);
    let sheets = report.data["sheets"].as_array().unwrap();
    assert!(sheets.iter().any(|s| s["path"] == "/shared_with_project_a/"));
    eprintln!("ERC findings by sheet: {:?}", sheets.iter().map(|s| (s["path"].as_str(), s["violations"].as_array().unwrap().len())).collect::<Vec<_>>());
}

fn lexical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    super::agents::strip_verbatim_prefix(out)
}

pub(super) fn normalize_sheet_path(path: &Path) -> PathBuf {
    if let Ok(c) = super::agents::canonical_path(path) {
        return c;
    }
    // Canonicalize the deepest existing ancestor so non-existent paths under symlinks
    // (e.g. macOS `/var` -> `/private/var`) normalize identically before and after creation.
    let lex = lexical_path(path);
    let mut cur = lex.as_path();
    let mut tail = Vec::new();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(mut canon) = super::agents::canonical_path(parent) {
            for part in tail.into_iter().rev() {
                canon.push(part);
            }
            return canon;
        }
        cur = parent;
    }
    lex
}

fn record_link_dep(
    logical: &Path,
    actual: &Path,
    disk_stamps: &mut HashMap<PathBuf, Option<Stamp>>,
    link_deps: &mut HashSet<PathBuf>,
) {
    // Keep the uncollapsed logical path (do NOT collapse `link/..` lexically) so POSIX symlink
    // traversal through `..` follows the live symlink target on subsequent Stamp::of checks.
    if logical != actual {
        disk_stamps.insert(logical.to_path_buf(), Stamp::of(logical));
        link_deps.insert(logical.to_path_buf());
    }
}

#[derive(Default)]
struct WalkState {
    paths: crate::editors::schematic_hierarchy::SheetPaths,
    seen: HashSet<PathBuf>,
    staged: HashMap<PathBuf, PathBuf>,
    visited_logical: HashMap<PathBuf, PathBuf>,
    stack: Vec<PathBuf>,
    disk_stamps: HashMap<PathBuf, Option<Stamp>>,
    link_deps: HashSet<PathBuf>,
    alias_texts: HashMap<PathBuf, String>,
}

fn normalize_sheet_ref(raw: &str) -> String {
    raw.trim().replace('\\', "/")
}

fn sheets(
    live: (&Path, &str),
    open_sheets: &HashMap<PathBuf, String>,
    state: &mut WalkState,
    src: &Path,
    scratch: &Path,
    text: &str,
) -> Result<(), String> {
    let tree = parse(text).map_err(|e| e.to_string())?;
    for sheet in tree.all("sheet") {
        let name = state.paths.resolve(&sheet.sheet_file().ok_or("Missing sheet filename")?);
        snapshot_sheet(live, open_sheets, state, src, scratch, &name)?;
    }
    Ok(())
}

fn snapshot_sheet(
    live: (&Path, &str),
    open_sheets: &HashMap<PathBuf, String>,
    state: &mut WalkState,
    src: &Path,
    scratch: &Path,
    name: &str,
) -> Result<(), String> {
    let name = normalize_sheet_ref(name);
    let name = Path::new(&name);
    if name
        .components()
        .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir | Component::ParentDir))
        || name.extension().is_none_or(|e| e != "kicad_sch")
    {
        return Err(format!("Cannot snapshot external sheet {}", name.display()));
    }
    let source = src.join(name);
    let target = snapshot_path(scratch, &source)?;
    // Keep the logical directory for nested links, but match live buffers
    // by canonical (or normalized, for unsaved new sheets) path.
    let actual = normalize_sheet_path(&source);
    let logical_norm = lexical_path(&source);
    record_link_dep(&source, &actual, &mut state.disk_stamps, &mut state.link_deps);
    state.seen.insert(actual.clone());
    if let Some(prev) = state.staged.get(&target) {
        if *prev != actual {
            return Err(format!(
                "Conflicting sheet path {} collides with staged {}",
                source.display(),
                target.display()
            ));
        }
        return Ok(());
    }
    if state.stack.contains(&actual) {
        return Ok(());
    }
    state.staged.insert(target.clone(), actual.clone());
    let child = if actual == live.0 {
        state.alias_texts.insert(logical_norm, live.1.to_owned());
        live.1.to_owned()
    } else if let Some(open) = open_sheets.get(&actual) {
        state.alias_texts.insert(logical_norm, open.clone());
        open.clone()
    } else {
        state.disk_stamps.entry(actual.clone()).or_insert_with(|| Stamp::of(&source));
        fs::read_to_string(&source).map_err(|e| format!("{}: {e}", source.display()))?
    };
    fs::create_dir_all(target.parent().unwrap()).map_err(|e| e.to_string())?;
    persist(&target, child.as_bytes()).map_err(|e| e.to_string())?;
    state.stack.push(actual);
    let res = sheets(
        live,
        open_sheets,
        state,
        source.parent().unwrap(),
        scratch,
        &child,
    );
    state.stack.pop();
    res
}

/// `(path, Some((handle, revision)), None)` for an open sheet consumed by a check, or
/// `(path, None, pre_read_disk_stamp)` for a consumed sheet that was disk-only at check start.
pub(crate) type SheetStamp = (PathBuf, Option<(u64, u64)>, Option<Stamp>);

/// Walk referenced child sheets in memory (no scratch staging) to identify which sheets belong to
/// a root's hierarchy, including any additional `schematic.top_level_sheets` in `.kicad_pro`.
fn collect_hierarchy_paths(
    root_path: &Path,
    root_text: &str,
    open_sheets: &HashMap<PathBuf, String>,
    state: &mut WalkState,
) -> Result<(), String> {
    let Some(base) = root_path.parent() else { return Ok(()) };
    state.paths = crate::editors::schematic_hierarchy::SheetPaths::load(root_path);
    collect_sheet_paths(base, root_text, open_sheets, state)?;
    if let Ok(bytes) = fs::read(root_path.with_extension("kicad_pro"))
        && let Ok(settings) = super::jsonc::parse(&bytes)
        && let Some(tops) = settings["schematic"]["top_level_sheets"].as_array()
    {
        for top in tops {
            if let Some(name) = top_sheet_file(top) {
                let p = Path::new(&name);
                if p.components()
                    .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir | Component::ParentDir))
                    || p.extension().is_none_or(|e| e != "kicad_sch")
                {
                    continue;
                }
                let source = base.join(p);
                let actual = normalize_sheet_path(&source);
                let logical_norm = lexical_path(&source);
                record_link_dep(&source, &actual, &mut state.disk_stamps, &mut state.link_deps);
                state.seen.insert(actual.clone());
                if let Some(prev) = state.visited_logical.get(&logical_norm) {
                    if *prev != actual {
                        return Err(format!(
                            "Conflicting sheet path {} collides with {}",
                            source.display(),
                            logical_norm.display()
                        ));
                    }
                    continue;
                }
                if state.stack.contains(&actual) {
                    continue;
                }
                state.visited_logical.insert(logical_norm.clone(), actual.clone());
                let child = if let Some(open) = open_sheets.get(&actual) {
                    state.alias_texts.insert(logical_norm, open.clone());
                    Some(open.clone())
                } else {
                    state.disk_stamps.entry(actual.clone()).or_insert_with(|| Stamp::of(&source));
                    fs::read_to_string(&source).ok()
                };
                if let Some(child) = child {
                    state.stack.push(actual);
                    let res = collect_sheet_paths(source.parent().unwrap_or(base), &child, open_sheets, state);
                    state.stack.pop();
                    res?;
                }
            }
        }
    }
    Ok(())
}

fn collect_sheet_paths(
    src: &Path,
    text: &str,
    open_sheets: &HashMap<PathBuf, String>,
    state: &mut WalkState,
) -> Result<(), String> {
    let Ok(tree) = parse(text) else { return Ok(()) };
    for sheet in tree.all("sheet") {
        let Some(name_str) = sheet.sheet_file() else {
            continue;
        };
        let name_str = state.paths.resolve(&name_str);
        let name = Path::new(&name_str);
        if name
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir | Component::ParentDir))
            || name.extension().is_none_or(|e| e != "kicad_sch")
        {
            continue;
        }
        let source = src.join(name);
        let actual = normalize_sheet_path(&source);
        let logical_norm = lexical_path(&source);
        record_link_dep(&source, &actual, &mut state.disk_stamps, &mut state.link_deps);
        state.seen.insert(actual.clone());
        if let Some(prev) = state.visited_logical.get(&logical_norm) {
            if *prev != actual {
                return Err(format!(
                    "Conflicting sheet path {} collides with {}",
                    source.display(),
                    logical_norm.display()
                ));
            }
            continue;
        }
        if state.stack.contains(&actual) {
            continue;
        }
        state.visited_logical.insert(logical_norm.clone(), actual.clone());
        let child = if let Some(open) = open_sheets.get(&actual) {
            state.alias_texts.insert(logical_norm, open.clone());
            Some(open.clone())
        } else {
            state.disk_stamps.entry(actual.clone()).or_insert_with(|| Stamp::of(&source));
            fs::read_to_string(&source).ok()
        };
        if let Some(child) = child {
            state.stack.push(actual);
            let res = collect_sheet_paths(source.parent().unwrap_or(src), &child, open_sheets, state);
            state.stack.pop();
            res?;
        }
    }
    Ok(())
}

fn consumed_sheet_stamps(
    live: &Path,
    open_stamps: &HashMap<PathBuf, (u64, u64)>,
    disk_stamps: &HashMap<PathBuf, Option<Stamp>>,
    seen: &HashSet<PathBuf>,
) -> Vec<SheetStamp> {
    let mut out: Vec<SheetStamp> = seen
        .iter()
        .filter(|p| p.as_path() != live)
        .map(|p| {
            if let Some(&hr) = open_stamps.get(p) {
                (p.clone(), Some(hr), None)
            } else {
                let disk = disk_stamps.get(p).copied().unwrap_or_else(|| Stamp::of(p));
                (p.clone(), None, disk)
            }
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Whether any consumed sheet dependency has changed, disappeared, been replaced by a new handle,
/// or (if previously disk-only) changed on disk or been opened and edited since the check began.
pub(crate) fn deps_outdated(deps: &[SheetStamp]) -> bool {
    let mut open = Vec::new();
    if deps.iter().any(|d| d.0.extension().is_some_and(|e| e == "kicad_sch")) {
        // The last hold waits for the turn on drop. Release the list lock first.
        open.extend(super::lock_opened().iter().rev()
            .filter_map(|o| Some((o.place.path().clone(), o.origin.upgrade()?))));
    }
    deps_outdated_with(deps, open, |origin| Ok((origin.handle(), origin.revision()?)))
}

fn deps_outdated_with<T>(
    deps: &[SheetStamp],
    open: impl IntoIterator<Item = (PathBuf, T)>,
    revision: impl Fn(T) -> Result<(u64, u64), String>,
) -> bool {
    // Newest handle first. Only the first match for a consumed path matters.
    let mut needed: HashSet<_> = deps.iter().map(|d| d.0.as_path()).collect();
    let mut open_now = HashMap::new();
    for (path, origin) in open {
        if path.extension().is_none_or(|e| e != "kicad_sch") {
            continue;
        }
        let key = normalize_sheet_path(&path);
        if !needed.remove(key.as_path()) {
            continue;
        }
        // A busy sheet may have unsaved edits even when its disk stamp still matches.
        let Ok(stamp) = revision(origin) else { return true };
        open_now.insert(key, stamp);
    }
    deps.iter().any(|(path, open_was, disk_was)| match (open_was, open_now.get(path)) {
        (Some(was), Some(cur)) => cur != was,
        (Some(_), None) => true,
        (None, Some((_, cur_rev))) => *cur_rev > 0 || Stamp::of(path) != *disk_was,
        (None, None) => Stamp::of(path) != *disk_was,
    })
}

#[test]
fn busy_sheet_opened_after_a_disk_check_cannot_look_current() {
    let dir = tempfile::tempdir().unwrap();
    let sheet = normalize_sheet_path(&dir.path().join("child.kicad_sch"));
    fs::write(&sheet, b"unchanged").unwrap();
    let deps = [(sheet.clone(), None, Stamp::of(&sheet))];
    let open = [(sheet, ())];
    assert!(!deps_outdated_with(&deps, open.clone(), |_| Ok((7, 0))));
    assert!(deps_outdated_with(&deps, open.clone(), |_| Ok((7, 1))));
    assert!(deps_outdated_with(&deps, open, |_| Err("document busy".into())));
}

#[test]
fn dependency_checks_skip_boards_and_unrelated_sheets() {
    let dir = tempfile::tempdir().unwrap();
    let sheet = normalize_sheet_path(&dir.path().join("child.kicad_sch"));
    let deps = [(sheet.clone(), Some((7, 1)), None)];
    let open = [
        (sheet.with_extension("kicad_pcb"), 1),
        (dir.path().join("other.kicad_sch"), 2),
        (sheet.clone(), 7),
        (sheet, 6), // Older handle for the same sheet.
    ];
    assert!(!deps_outdated_with(&deps, open, |handle| {
        assert_eq!(handle, 7);
        Ok((handle, 1))
    }));
}

/// The document as it was when a check was asked for. `run` needs no document, so it belongs on
/// a worker; `Document::markers` then ties the report to the live items.
pub struct Check {
    text: String,
    path: PathBuf,
    revision: u64,
    /// The project and place of the copy that was open.
    shown: Option<(String, String)>,
    project_dir: Option<PathBuf>,
    parity: bool,
    /// Live text of other open `.kicad_sch` sheets captured at check start (keyed by normalized/canonical path).
    open_sheets: HashMap<PathBuf, String>,
    /// `(handle, revision)` of other open `.kicad_sch` sheets captured at check start, for outdatedness checks.
    open_stamps: HashMap<PathBuf, (u64, u64)>,
}

pub struct Report {
    data: Value,
    /// The checked text, which tells its own findings from another sheet's.
    text: String,
    /// Whether that text was the root sheet, or a board.
    root: bool,
    schematic: bool,
    exclusions: ProjectExclusions,
    pub revision: u64,
    within: Option<(String, String)>,
    project_dir: Option<PathBuf>,
    /// Dependency stamps of consumed sibling/child/top-level sheets for outdatedness checks.
    pub(crate) consumed_deps: Vec<SheetStamp>,
}

/// The project of a copy, by its name and the UUID of its root.
fn project_of(shown: Option<(String, String)>) -> Option<(String, String)> {
    shown.map(|(name, place)| (name, place.split('/').nth(1).unwrap_or_default().to_owned()))
}

impl Report {
    /// Number of violations in this report suppressed by project DRC/ERC exclusions.
    pub fn excluded_count(&self) -> usize {
        let layer_aliases = (!self.schematic).then(|| BoardLayerAliases::from_board_text(&self.text));
        let count_list = |list: &Value, sheet_path: Option<&str>| -> usize {
            list.as_array()
                .map(|arr| {
                    arr.iter()
                        .filter(|v| {
                            self.exclusions.is_excluded_with_aliases(
                                v,
                                self.schematic,
                                sheet_path,
                                layer_aliases.as_ref(),
                            )
                        })
                        .count()
                })
                .unwrap_or(0)
        };
        if self.schematic {
            self.data["sheets"]
                .as_array()
                .map(|sheets| {
                    sheets
                        .iter()
                        .map(|s| {
                            let sp = s["uuid_path"]
                                .as_str()
                                .filter(|p| !p.is_empty())
                                .or_else(|| s["path"].as_str());
                            count_list(&s["violations"], sp)
                        })
                        .sum()
                })
                .unwrap_or(0)
        } else {
            count_list(&self.data["violations"], None)
                + count_list(&self.data["unconnected_items"], None)
                + self
                    .data
                    .get("schematic_parity")
                    .map(|v| count_list(v, None))
                    .unwrap_or(0)
        }
    }
}

/// Normalized exclusion rule parsed from a KiCad `.kicad_pro` file.
#[derive(Debug, Clone, PartialEq)]
struct ExclusionRule {
    /// Normalized violation type (e.g. `"lib_footprint_mismatch"`).
    error_type: String,
    /// Item UUIDs targeted by this exclusion (empty means match by position).
    items: Vec<String>,
    /// Optional marker position in mm.
    pos_mm: Option<[f64; 2]>,
    /// Optional exact marker position in nm.
    pos_nm: Option<[i64; 2]>,
    /// Optional DRC board layer in protobuf form (e.g. `"BL_F_Cu"`).
    layer: Option<String>,
    /// Optional hierarchical sheet UUID path for ERC exclusions (e.g. `"/root/sub"`).
    sheet_path: Option<String>,
}

/// Project-level DRC and ERC exclusions loaded from `.kicad_pro`.
#[derive(Debug, Clone, Default)]
pub struct ProjectExclusions {
    drc: Vec<ExclusionRule>,
    erc: Vec<ExclusionRule>,
}

/// Bidirectional KiCad 17.4 DRC report-code ↔ `DrcErrorType` protobuf enum table
/// (`pcbnew/drc/drc_item.cpp` + `pcbnew/api/api_pcb_enums.cpp`).
const DRC_CODE_TO_PROTO: &[(&str, &str)] = &[
    ("unconnected_items", "DRCET_UNCONNECTED_ITEMS"),
    ("shorting_items", "DRCET_SHORTING_ITEMS"),
    ("items_not_allowed", "DRCET_ALLOWED_ITEMS"),
    ("text_on_edge_cuts", "DRCET_TEXT_ON_EDGECUTS"),
    ("clearance", "DRCET_CLEARANCE"),
    ("creepage", "DRCET_CREEPAGE"),
    ("tracks_crossing", "DRCET_TRACKS_CROSSING"),
    ("copper_edge_clearance", "DRCET_EDGE_CLEARANCE"),
    ("copper_outside_board", "DRCET_COPPER_OUTSIDE_BOARD"),
    ("isolated_copper", "DRCET_ISOLATED_COPPER"),
    ("starved_thermal", "DRCET_STARVED_THERMAL"),
    ("via_dangling", "DRCET_DANGLING_VIA"),
    ("track_dangling", "DRCET_DANGLING_TRACK"),
    ("hole_clearance", "DRCET_HOLE_CLEARANCE"),
    ("hole_to_hole", "DRCET_DRILLED_HOLES_TOO_CLOSE"),
    ("holes_co_located", "DRCET_DRILLED_HOLES_COLOCATED"),
    ("connection_width", "DRCET_CONNECTION_WIDTH"),
    ("track_width", "DRCET_TRACK_WIDTH"),
    ("track_angle", "DRCET_TRACK_ANGLE"),
    ("track_segment_length", "DRCET_TRACK_SEGMENT_LENGTH"),
    ("annular_width", "DRCET_ANNULAR_WIDTH"),
    ("drill_out_of_range", "DRCET_DRILL_OUT_OF_RANGE"),
    ("via_diameter", "DRCET_VIA_DIAMETER"),
    ("padstack", "DRCET_PADSTACK"),
    ("padstack_invalid", "DRCET_PADSTACK_INVALID"),
    ("microvia_drill_out_of_range", "DRCET_MICROVIA_DRILL_OUT_OF_RANGE"),
    ("malformed_microvia_stack_span", "DRCET_MALFORMED_MICROVIA_STACK_SPAN"),
    ("microvia_stack_not_filled", "DRCET_MICROVIA_STACK_NOT_FILLED"),
    ("microvia_stack_depth", "DRCET_MICROVIA_STACK_DEPTH"),
    ("hole_aspect_ratio", "DRCET_HOLE_ASPECT_RATIO"),
    ("microvia_crosses_core", "DRCET_MICROVIA_CROSSES_CORE"),
    ("microvia_spans_dielectrics", "DRCET_MICROVIA_SPANS_DIELECTRICS"),
    ("courtyards_overlap", "DRCET_OVERLAPPING_FOOTPRINTS"),
    ("missing_courtyard", "DRCET_MISSING_COURTYARD"),
    ("malformed_courtyard", "DRCET_MALFORMED_COURTYARD"),
    ("pth_inside_courtyard", "DRCET_PTH_IN_COURTYARD"),
    ("npth_inside_courtyard", "DRCET_NPTH_IN_COURTYARD"),
    ("item_on_disabled_layer", "DRCET_DISABLED_LAYER_ITEM"),
    ("invalid_outline", "DRCET_INVALID_OUTLINE"),
    ("duplicate_footprints", "DRCET_DUPLICATE_FOOTPRINT"),
    ("missing_footprint", "DRCET_MISSING_FOOTPRINT"),
    ("extra_footprint", "DRCET_EXTRA_FOOTPRINT"),
    ("net_conflict", "DRCET_NET_CONFLICT"),
    ("footprint_symbol_mismatch", "DRCET_SCHEMATIC_PARITY"),
    ("footprint_filters_mismatch", "DRCET_FOOTPRINT_FILTERS"),
    ("footprint_symbol_field_mismatch", "DRCET_SCHEMATIC_FIELDS_PARITY"),
    ("lib_footprint_issues", "DRCET_LIB_FOOTPRINT_ISSUES"),
    ("lib_footprint_mismatch", "DRCET_LIB_FOOTPRINT_MISMATCH"),
    ("unresolved_variable", "DRCET_UNRESOLVED_VARIABLE"),
    ("assertion_failure", "DRCET_ASSERTION_FAILURE"),
    ("generic_warning", "DRCET_GENERIC_WARNING"),
    ("generic_error", "DRCET_GENERIC_ERROR"),
    ("copper_sliver", "DRCET_COPPER_SLIVER"),
    ("solder_mask_bridge", "DRCET_SOLDERMASK_BRIDGE"),
    ("silk_over_copper", "DRCET_SILK_MASK_CLEARANCE"),
    ("silk_edge_clearance", "DRCET_SILK_EDGE_CLEARANCE"),
    ("silk_overlap", "DRCET_SILK_CLEARANCE"),
    ("line_width", "DRCET_LINE_WIDTH"),
    ("text_height", "DRCET_TEXT_HEIGHT"),
    ("length_out_of_range", "DRCET_LENGTH_OUT_OF_RANGE"),
    ("net_chain_stub_length", "DRCET_NET_CHAIN_STUB_TOO_LONG"),
    ("net_chain_return_path", "DRCET_NET_CHAIN_RETURN_PATH_BREAK"),
    ("net_chain_tuning_profiles", "DRCET_NET_CHAIN_TUNING_PROFILES"),
    ("skew_out_of_range", "DRCET_SKEW_OUT_OF_RANGE"),
    ("too_many_vias", "DRCET_VIA_COUNT_OUT_OF_RANGE"),
    ("diff_pair_gap_out_of_range", "DRCET_DIFF_PAIR_GAP_OUT_OF_RANGE"),
    ("diff_pair_uncoupled_length_too_long", "DRCET_DIFF_PAIR_UNCOUPLED_LENGTH_TOO_LONG"),
    ("footprint", "DRCET_FOOTPRINT"),
    ("footprint_type_mismatch", "DRCET_FOOTPRINT_TYPE_MISMATCH"),
    ("through_hole_pad_without_hole", "DRCET_PAD_TH_WITH_NO_HOLE"),
    ("footprint_scaled_with_pads", "DRCET_FOOTPRINT_SCALED_WITH_PADS"),
    ("mirrored_text_on_front_layer", "DRCET_MIRRORED_TEXT_ON_FRONT_LAYER"),
    ("nonmirrored_text_on_back_layer", "DRCET_NONMIRRORED_TEXT_ON_BACK_LAYER"),
    ("missing_tuning_profile", "DRCET_MISSING_TUNING_PROFILE"),
    ("tuning_profile_track_geometries", "DRCET_TUNING_PROFILE_IMPLICIT_RULES"),
    ("track_on_post_machined_layer", "DRCET_TRACK_ON_POST_MACHINED_LAYER"),
    ("track_not_centered_on_via", "DRCET_TRACK_NOT_CENTERED_ON_VIA"),
];

/// Bidirectional KiCad 17.4 ERC report-code ↔ `ErcErrorType` protobuf enum table
/// (`eeschema/erc/erc_item.cpp` + `eeschema/api/api_sch_enums.cpp`).
const ERC_CODE_TO_PROTO: &[(&str, &str)] = &[
    ("duplicate_sheet_names", "ERCET_DUPLICATE_SHEET_NAME"),
    ("endpoint_off_grid", "ERCET_ENDPOINT_OFF_GRID"),
    ("pin_not_connected", "ERCET_PIN_NOT_CONNECTED"),
    ("pin_not_driven", "ERCET_PIN_NOT_DRIVEN"),
    ("power_pin_not_driven", "ERCET_POWERPIN_NOT_DRIVEN"),
    ("duplicate_pins", "ERCET_DUPLICATE_PIN_ERROR"),
    ("wired_implicit_power", "ERCET_WIRED_IMPLICIT_POWER"),
    ("pin_to_pin", "ERCET_PIN_TO_PIN_ERROR"),
    ("pin_to_pin", "ERCET_PIN_TO_PIN_WARNING"),
    ("generic-warning", "ERCET_GENERIC_WARNING"),
    ("generic-error", "ERCET_GENERIC_ERROR"),
    ("hier_label_mismatch", "ERCET_HIERARCHICAL_LABEL"),
    ("four_way_junction", "ERCET_FOUR_WAY_JUNCTION"),
    ("label_multiple_wires", "ERCET_LABEL_MULTIPLE_WIRES"),
    ("no_connect_connected", "ERCET_NOCONNECT_CONNECTED"),
    ("no_connect_dangling", "ERCET_NOCONNECT_NOT_CONNECTED"),
    ("label_dangling", "ERCET_LABEL_NOT_CONNECTED"),
    ("isolated_pin_label", "ERCET_LABEL_SINGLE_PIN"),
    ("similar_labels", "ERCET_SIMILAR_LABELS"),
    ("similar_power", "ERCET_SIMILAR_POWER"),
    ("similar_label_and_power", "ERCET_SIMILAR_LABEL_AND_POWER"),
    ("single_global_label", "ERCET_SINGLE_GLOBAL_LABEL"),
    ("same_local_global_label", "ERCET_SAME_LOCAL_GLOBAL_LABEL"),
    ("same_local_global_power", "ERCET_SAME_LOCAL_GLOBAL_POWER"),
    ("different_unit_footprint", "ERCET_DIFFERENT_UNIT_FP"),
    ("different_unit_net", "ERCET_DIFFERENT_UNIT_NET"),
    ("bus_definition_conflict", "ERCET_BUS_ALIAS_CONFLICT"),
    ("multiple_net_names", "ERCET_DRIVER_CONFLICT"),
    ("net_not_bus_member", "ERCET_BUS_ENTRY_CONFLICT"),
    ("bus_to_bus_conflict", "ERCET_BUS_TO_BUS_CONFLICT"),
    ("bus_to_net_conflict", "ERCET_BUS_TO_NET_CONFLICT"),
    ("ground_pin_not_ground", "ERCET_GROUND_PIN_NOT_GROUND"),
    ("stacked_pin_name", "ERCET_STACKED_PIN_SYNTAX"),
    ("field_name_whitespace", "ERCET_FIELD_NAME_WHITESPACE"),
    ("empty_label_name", "ERCET_EMPTY_LABEL_NAME"),
    ("empty_power_value", "ERCET_EMPTY_POWER_VALUE"),
    ("duplicate_sheet_suffix", "ERCET_DUPLICATE_SHEET_SUFFIX"),
    ("ref_suffix_mismatch", "ERCET_REF_SUFFIX_MISMATCH"),
    ("pin_map_bad_pad", "ERCET_PIN_MAP_BAD_PAD"),
    ("pin_map_unmapped_pin", "ERCET_PIN_MAP_UNMAPPED_PIN"),
    ("pin_map_duplicate_pad", "ERCET_PIN_MAP_DUPLICATE_PAD"),
    ("pin_map_stale_pin", "ERCET_PIN_MAP_STALE_PIN"),
    ("unresolved_variable", "ERCET_UNRESOLVED_VARIABLE"),
    ("undefined_netclass", "ERCET_UNDEFINED_NETCLASS"),
    ("simulation_model_issue", "ERCET_SIMULATION_MODEL"),
    ("wire_dangling", "ERCET_WIRE_DANGLING"),
    ("lib_symbol_issues", "ERCET_LIB_SYMBOL_ISSUES"),
    ("lib_symbol_mismatch", "ERCET_LIB_SYMBOL_MISMATCH"),
    ("lib_part_not_released", "ERCET_LIB_PART_NOT_RELEASED"),
    ("footprint_link_issues", "ERCET_FOOTPRINT_LINK_ISSUES"),
    ("footprint_filter", "ERCET_FOOTPRINT_FILTERS"),
    ("unannotated", "ERCET_UNANNOTATED"),
    ("extra_units", "ERCET_EXTRA_UNITS"),
    ("missing_unit", "ERCET_MISSING_UNIT"),
    ("missing_input_pin", "ERCET_MISSING_INPUT_PIN"),
    ("missing_bidi_pin", "ERCET_MISSING_BIDI_PIN"),
    ("missing_power_pin", "ERCET_MISSING_POWER_INPUT_PIN"),
    ("unit_value_mismatch", "ERCET_DIFFERENT_UNIT_VALUE"),
    ("duplicate_reference", "ERCET_DUPLICATE_REFERENCE"),
    ("bus_entry_needed", "ERCET_BUS_ENTRY_NEEDED"),
    ("unconnected_wire_endpoint", "ERCET_UNCONNECTED_WIRE_ENDPOINT"),
    ("variant_symbol_invalid", "ERCET_VARIANT_SYMBOL_INVALID"),
    ("variant_symbol_incompatible", "ERCET_VARIANT_SYMBOL_INCOMPATIBLE"),
    ("annotation_action", "ERCET_ANNOTATION_ACTION"),
];

const NIL_UUID: &str = "00000000-0000-0000-0000-000000000000";

fn normalize_error_type(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.eq_ignore_ascii_case("DRCET_TEXT_THICKNESS")
        || trimmed.eq_ignore_ascii_case("text_thickness")
    {
        return "line_width".to_owned();
    }
    if trimmed.eq_ignore_ascii_case("generic_warning") {
        return "generic_warning".to_owned();
    }
    if trimmed.eq_ignore_ascii_case("generic_error") {
        return "generic_error".to_owned();
    }
    for &(code, proto) in DRC_CODE_TO_PROTO.iter().chain(ERC_CODE_TO_PROTO.iter()) {
        if trimmed.eq_ignore_ascii_case(code) || trimmed.eq_ignore_ascii_case(proto) {
            return code.to_owned();
        }
    }
    // Legacy `ERCE_*` / `DRCE_*` prefixes (e.g. KiCad 9/hand-written fixtures).
    if let Some(rest) = trimmed.strip_prefix("ERCE_") {
        let candidate = format!("ERCET_{rest}");
        if let Some(&(code, _)) = ERC_CODE_TO_PROTO
            .iter()
            .find(|(_, p)| p.eq_ignore_ascii_case(&candidate))
        {
            return code.to_owned();
        }
    }
    if let Some(rest) = trimmed.strip_prefix("DRCE_") {
        let candidate = format!("DRCET_{rest}");
        if let Some(&(code, _)) = DRC_CODE_TO_PROTO
            .iter()
            .find(|(_, p)| p.eq_ignore_ascii_case(&candidate))
        {
            return code.to_owned();
        }
    }
    let stripped = trimmed
        .strip_prefix("DRCET_")
        .or_else(|| trimmed.strip_prefix("ERCET_"))
        .or_else(|| trimmed.strip_prefix("ERCE_"))
        .or_else(|| trimmed.strip_prefix("DRCE_"))
        .or_else(|| trimmed.strip_prefix("DRC_"))
        .or_else(|| trimmed.strip_prefix("ERC_"))
        .unwrap_or(trimmed);
    stripped.to_ascii_lowercase()
}

fn report_code_to_proto(
    code: &str,
    is_warning: bool,
    schematic: bool,
) -> Result<&'static str, String> {
    let trimmed = code.trim();
    if trimmed.is_empty() {
        return Err("Cannot exclude violation without a KiCad error type.".into());
    }
    if schematic {
        if trimmed.eq_ignore_ascii_case("pin_to_pin") {
            return Ok(if is_warning {
                "ERCET_PIN_TO_PIN_WARNING"
            } else {
                "ERCET_PIN_TO_PIN_ERROR"
            });
        }
        if trimmed.eq_ignore_ascii_case("generic_warning") {
            return Ok("ERCET_GENERIC_WARNING");
        }
        if trimmed.eq_ignore_ascii_case("generic_error") {
            return Ok("ERCET_GENERIC_ERROR");
        }
        if let Some(&(_, proto)) = ERC_CODE_TO_PROTO
            .iter()
            .find(|(c, p)| trimmed.eq_ignore_ascii_case(c) || trimmed.eq_ignore_ascii_case(p))
        {
            return Ok(proto);
        }
        return Err(format!("Unsupported ERC error type for exclusion: '{trimmed}'."));
    }
    if trimmed.eq_ignore_ascii_case("text_thickness")
        || trimmed.eq_ignore_ascii_case("DRCET_TEXT_THICKNESS")
    {
        return Ok("DRCET_LINE_WIDTH");
    }
    if let Some(&(_, proto)) = DRC_CODE_TO_PROTO
        .iter()
        .find(|(c, p)| trimmed.eq_ignore_ascii_case(c) || trimmed.eq_ignore_ascii_case(p))
    {
        return Ok(proto);
    }
    Err(format!("Unsupported DRC error type for exclusion: '{trimmed}'."))
}

fn drc_marker_type_for_proto(proto: &str) -> &'static str {
    // Matches `PCB_MARKER::PCB_MARKER` (`pcbnew/pcb_marker.cpp:65-85`).
    match proto {
        "DRCET_UNCONNECTED_ITEMS" => "MT_RATSNEST",
        "DRCET_MISSING_FOOTPRINT"
        | "DRCET_DUPLICATE_FOOTPRINT"
        | "DRCET_EXTRA_FOOTPRINT"
        | "DRCET_NET_CONFLICT"
        | "DRCET_SCHEMATIC_PARITY"
        | "DRCET_SCHEMATIC_FIELDS_PARITY"
        | "DRCET_FOOTPRINT_FILTERS" => "MT_PARITY",
        _ => "MT_DRC",
    }
}

fn drc_proto_stores_layer(proto: &str) -> bool {
    // Matches `PCB_MARKER::ToProto` (`pcbnew/pcb_marker.cpp:124-137`).
    matches!(
        proto,
        "DRCET_COPPER_SLIVER"
            | "DRCET_GENERIC_WARNING"
            | "DRCET_GENERIC_ERROR"
            | "DRCET_UNCONNECTED_ITEMS"
            | "DRCET_STARVED_THERMAL"
    )
}

fn is_canonical_proto_board_layer(bl: &str) -> bool {
    if matches!(
        bl,
        "BL_F_Cu"
            | "BL_B_Cu"
            | "BL_F_Adhes"
            | "BL_B_Adhes"
            | "BL_F_Paste"
            | "BL_B_Paste"
            | "BL_F_SilkS"
            | "BL_B_SilkS"
            | "BL_F_Mask"
            | "BL_B_Mask"
            | "BL_Dwgs_User"
            | "BL_Cmts_User"
            | "BL_Eco1_User"
            | "BL_Eco2_User"
            | "BL_Edge_Cuts"
            | "BL_Margin"
            | "BL_F_CrtYd"
            | "BL_B_CrtYd"
            | "BL_F_Fab"
            | "BL_B_Fab"
            | "BL_Rescue"
    ) {
        return true;
    }
    if let Some(rest) = bl.strip_prefix("BL_In").and_then(|s| s.strip_suffix("_Cu")) {
        if let Ok(n) = rest.parse::<u8>() {
            return (1..=30).contains(&n) && rest == n.to_string();
        }
    }
    if let Some(rest) = bl.strip_prefix("BL_User_") {
        if let Ok(n) = rest.parse::<u8>() {
            return (1..=45).contains(&n) && rest == n.to_string();
        }
    }
    false
}

fn proto_board_layer_name(layer: &str) -> Option<String> {
    let trimmed = layer.trim();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.starts_with("BL_") {
        return is_canonical_proto_board_layer(trimmed).then(|| trimmed.to_owned());
    }
    let normalized = match trimmed {
        "F.Silkscreen" => "F_SilkS".to_owned(),
        "B.Silkscreen" => "B_SilkS".to_owned(),
        "F.Courtyard" => "F_CrtYd".to_owned(),
        "B.Courtyard" => "B_CrtYd".to_owned(),
        "User.Drawings" => "Dwgs_User".to_owned(),
        "User.Comments" => "Cmts_User".to_owned(),
        "User.Eco1" => "Eco1_User".to_owned(),
        "User.Eco2" => "Eco2_User".to_owned(),
        other => other.replace('.', "_"),
    };
    let candidate = format!("BL_{normalized}");
    is_canonical_proto_board_layer(&candidate).then_some(candidate)
}

/// Mapping from displayed board layer names (from a board's `(layers ...)` table, where a
/// layer may carry a user-defined display alias) to canonical KiCad layer names.
/// Duplicate displayed names are recorded as `None` (ambiguous) so they never guess.
#[derive(Debug, Clone, Default)]
pub struct BoardLayerAliases {
    by_display: HashMap<String, Option<String>>,
}

impl BoardLayerAliases {
    pub fn from_board_text(board_text: &str) -> Self {
        let Ok(root) = crate::editors::sexpr::parse(board_text) else {
            return Self::default();
        };
        let Some(layers) = root.get("layers") else {
            return Self::default();
        };
        let mut by_display: HashMap<String, Option<String>> = HashMap::new();
        for entry in layers.items().iter().skip(1) {
            let canonical_owned = entry.arg(0);
            let canonical = canonical_owned.trim();
            if canonical.is_empty() {
                continue;
            }
            let user_alias_owned = entry.arg(2);
            let user_alias = user_alias_owned.trim();
            let display = if !user_alias.is_empty() {
                user_alias
            } else {
                canonical
            };
            match by_display.get_mut(display) {
                None => {
                    by_display.insert(display.to_owned(), Some(canonical.to_owned()));
                }
                Some(slot) => {
                    if slot.as_deref() != Some(canonical) {
                        *slot = None;
                    }
                }
            }
        }
        Self { by_display }
    }

    /// Resolve a report's displayed layer name to a canonical KiCad layer name.
    /// Checks the board's displayed-name map first (so user aliases that collide with canonical
    /// names resolve accurately or report ambiguity) before falling back to canonical names.
    pub fn resolve_to_canonical(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        if let Some(mapped) = self.by_display.get(trimmed) {
            return mapped.clone();
        }
        proto_board_layer_name(trimmed).map(|_| trimmed.to_owned())
    }

    /// Resolve a report's displayed layer name to a KiCad protobuf `BL_*` enum string.
    pub fn resolve_to_proto(&self, raw: &str) -> Option<String> {
        self.resolve_to_canonical(raw)
            .and_then(|c| proto_board_layer_name(&c))
    }
}

/// Collect all stored item identity UUIDs from a `.kicad_pcb` S-expression (`uuid`, `tstamp`,
/// `id`, including nested footprint pads/graphics/zones), excluding group `members` lists and
/// free-text strings.
pub fn collect_board_item_uuids(board_text: &str) -> HashSet<String> {
    fn walk(node: &crate::editors::sexpr::Sexpr, out: &mut HashSet<String>) {
        let key = node.key();
        if matches!(key, "uuid" | "tstamp" | "id") {
            let raw = node.arg(0);
            let trimmed = raw.trim();
            if is_valid_non_nil_uuid(trimmed) {
                out.insert(trimmed.to_ascii_lowercase());
            }
            return;
        }
        if key == "members" {
            return;
        }
        for child in node.items().iter().skip(1) {
            if !child.items().is_empty() {
                walk(child, out);
            }
        }
    }
    let mut out = HashSet::new();
    if let Ok(root) = crate::editors::sexpr::parse(board_text) {
        walk(&root, &mut out);
    }
    out
}

fn is_valid_non_nil_uuid(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.len() != 36 || trimmed.eq_ignore_ascii_case(NIL_UUID) {
        return false;
    }
    let bytes = trimmed.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        let is_dash = matches!(i, 8 | 13 | 18 | 23);
        if is_dash {
            if b != b'-' {
                return false;
            }
        } else if !b.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

fn parse_uuid_sheet_path(raw: &str) -> Option<Vec<String>> {
    let segs: Vec<String> = raw
        .trim()
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    if segs.is_empty() || !segs.iter().all(|s| is_valid_non_nil_uuid(s)) {
        return None;
    }
    Some(segs)
}

fn canonical_sheet_path(uuids: &[String]) -> String {
    let mut out = String::new();
    for u in uuids {
        out.push('/');
        out.push_str(&u.to_ascii_lowercase());
    }
    out
}

fn normalize_sheet_path_str(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_ascii_lowercase())
}

fn parse_proto_sheet_path(sp: &Value) -> Option<String> {
    if let Some(s) = sp.as_str() {
        return normalize_sheet_path_str(s);
    }
    let path_val = sp.get("path")?;
    if let Some(arr) = path_val.as_array() {
        let uuids: Vec<String> = arr
            .iter()
            .filter_map(|elem| {
                elem.as_str()
                    .or_else(|| elem.get("value").and_then(Value::as_str))
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case(NIL_UUID))
                    .map(str::to_owned)
            })
            .collect();
        if uuids.is_empty() {
            return None;
        }
        return Some(canonical_sheet_path(&uuids));
    }
    path_val.as_str().and_then(normalize_sheet_path_str)
}

/// Build a KiCad 10/17.4 protobuf-JSON `DrcExclusion` or `ErcExclusion` entry for `.kicad_pro`.
pub fn build_exclusion_entry(
    code: &str,
    pos_nm: [i64; 2],
    item_uuids: &[String],
    layer: Option<&str>,
    sheet_path: Option<&str>,
    is_warning: bool,
    schematic: bool,
) -> Result<Value, String> {
    let error_type = report_code_to_proto(code, is_warning, schematic)?;
    let items: Vec<Value> = item_uuids
        .iter()
        .map(|u| u.trim())
        .filter(|u| !u.is_empty() && !u.eq_ignore_ascii_case(NIL_UUID))
        .map(|u| json!({ "value": u }))
        .collect();

    // `sch_marker.cpp:125-142`: generic warning/error and unresolved variable markers on fields
    // without persistent KIIDs require the parent KIID + `child.text_value`, which reports omit.
    if schematic
        && items.is_empty()
        && matches!(
            error_type,
            "ERCET_GENERIC_WARNING" | "ERCET_GENERIC_ERROR" | "ERCET_UNRESOLVED_VARIABLE"
        )
    {
        return Err(format!(
            "Cannot exclude {error_type} without a stable item UUID or child text reference."
        ));
    }

    let mut marker = serde_json::Map::new();
    marker.insert("error_type".into(), Value::String(error_type.to_owned()));
    marker.insert(
        "position".into(),
        json!({
            "x_nm": pos_nm[0].to_string(),
            "y_nm": pos_nm[1].to_string(),
        }),
    );
    if !items.is_empty() {
        marker.insert("items".into(), Value::Array(items));
    }
    if !schematic {
        // `pcb_marker.cpp:118-146`: always emit `marker_type`, and emit `layer` ONLY for the
        // 5 layer-sensitive error types (defaulting undefined/missing layer to `BL_F_Cu`).
        marker.insert(
            "marker_type".into(),
            Value::String(drc_marker_type_for_proto(error_type).to_owned()),
        );
        if drc_proto_stores_layer(error_type) {
            let bl = match layer.map(str::trim).filter(|s| !s.is_empty()) {
                Some(raw) => proto_board_layer_name(raw).ok_or_else(|| {
                    format!(
                        "Cannot exclude {error_type}: unrecognized board layer '{raw}' (custom layer names cannot be mapped without canonical layer ID)."
                    )
                })?,
                None => "BL_F_Cu".to_owned(),
            };
            marker.insert("layer".into(), Value::String(bl));
        }
    } else {
        // `common/api/api_utils.cpp:328` (`PackSheetPath`): `SheetPath.path` is `repeated KIID`.
        if let Some(raw_sp) = sheet_path
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "/")
        {
            let uuids = parse_uuid_sheet_path(raw_sp).ok_or_else(|| {
                format!(
                    "Cannot exclude ERC violation: sheet path '{raw_sp}' does not contain valid KiCad sheet UUIDs."
                )
            })?;
            let packed: Vec<Value> = uuids.into_iter().map(|u| json!({ "value": u })).collect();
            marker.insert("sheet_specific_path".into(), json!({ "path": packed }));
        }
    }
    Ok(json!({ "marker": Value::Object(marker) }))
}

fn sorted_non_nil_uuids<'a>(iter: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = iter
        .into_iter()
        .map(str::trim)
        .filter(|u| !u.is_empty() && !u.eq_ignore_ascii_case(NIL_UUID))
        .map(str::to_ascii_lowercase)
        .collect();
    out.sort();
    out
}

fn exclusion_rules_match(a: &ExclusionRule, b: &ExclusionRule) -> bool {
    if a.error_type != b.error_type {
        return false;
    }
    if a.error_type != "unconnected_items" && a.layer != b.layer {
        return false;
    }
    if a.sheet_path != b.sheet_path {
        return false;
    }
    if sorted_non_nil_uuids(a.items.iter().map(String::as_str))
        != sorted_non_nil_uuids(b.items.iter().map(String::as_str))
    {
        return false;
    }
    match (a.pos_nm, b.pos_nm) {
        (Some(pa), Some(pb)) => pa == pb,
        _ => match (a.pos_mm, b.pos_mm) {
            (Some(pa), Some(pb)) => {
                (pa[0] - pb[0]).abs() <= 0.001 && (pa[1] - pb[1]).abs() <= 0.001
            }
            (None, None) => true,
            _ => false,
        },
    }
}

/// Idempotently append `entry` to `/board/design_settings/drc_exclusions` or `/erc/erc_exclusions`
/// in a parsed `.kicad_pro` JSON `Value`, returning `Ok(true)` if inserted or `Ok(false)` if an
/// equivalent exclusion already existed.
pub fn add_project_exclusion_value(
    root: &mut Value,
    entry: &Value,
    schematic: bool,
) -> Result<bool, String> {
    let new_rule = parse_exclusion_entry(entry)
        .ok_or_else(|| "Invalid exclusion entry.".to_owned())?;
    let root_obj = root
        .as_object_mut()
        .ok_or_else(|| "Project file root is not a JSON object.".to_owned())?;

    let arr = if schematic {
        let erc = root_obj
            .entry("erc")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let erc_obj = erc
            .as_object_mut()
            .ok_or_else(|| "Project file 'erc' section is not a JSON object.".to_owned())?;
        let list = erc_obj
            .entry("erc_exclusions")
            .or_insert_with(|| Value::Array(Vec::new()));
        list.as_array_mut()
            .ok_or_else(|| "Project file 'erc.erc_exclusions' is not a JSON array.".to_owned())?
    } else {
        let board = root_obj
            .entry("board")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let board_obj = board
            .as_object_mut()
            .ok_or_else(|| "Project file 'board' section is not a JSON object.".to_owned())?;
        let ds = board_obj
            .entry("design_settings")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        let ds_obj = ds
            .as_object_mut()
            .ok_or_else(|| "Project file 'board.design_settings' is not a JSON object.".to_owned())?;
        let list = ds_obj
            .entry("drc_exclusions")
            .or_insert_with(|| Value::Array(Vec::new()));
        list.as_array_mut().ok_or_else(|| {
            "Project file 'board.design_settings.drc_exclusions' is not a JSON array.".to_owned()
        })?
    };

    if arr
        .iter()
        .filter_map(parse_exclusion_entry)
        .any(|existing| exclusion_rules_match(&existing, &new_rule))
    {
        return Ok(false);
    }
    arr.push(entry.clone());
    Ok(true)
}

/// Pure JSON-to-JSON wrapper around `add_project_exclusion_value` for testing and validation.
pub fn add_project_exclusion_json(
    project_text: &str,
    entry: &Value,
    schematic: bool,
) -> Result<(String, bool), String> {
    let mut root: Value = super::jsonc::parse(project_text.as_bytes())
        .map_err(|e| format!("Could not parse project file: {e}"))?;
    let changed = add_project_exclusion_value(&mut root, entry, schematic)?;
    if !changed {
        return Ok((project_text.to_owned(), false));
    }
    let out = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    Ok((format!("{out}\n"), true))
}

fn parse_nm_i64(v: &Value) -> Option<i64> {
    if let Some(n) = v.as_i64() {
        Some(n)
    } else if let Some(s) = v.as_str() {
        s.trim().parse::<i64>().ok()
    } else {
        v.as_f64().map(|n| n.round() as i64)
    }
}

fn parse_exclusion_entry(entry: &Value) -> Option<ExclusionRule> {
    // KiCad 10 structured exclusion: {"marker": {"error_type": "DRCET_...", "items": [{"value": "..."}], "position": {"x_nm": "...", "y_nm": "..."}}}
    if let Some(marker) = entry.get("marker").or_else(|| entry.is_object().then_some(entry)) {
        let raw_type = marker
            .get("error_type")
            .or_else(|| marker.get("type"))
            .and_then(Value::as_str)?;
        let error_type = normalize_error_type(raw_type);
        let items: Vec<String> = marker
            .get("items")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|i| {
                        i.as_str()
                            .or_else(|| i.get("value").and_then(Value::as_str))
                            .or_else(|| i.get("uuid").and_then(Value::as_str))
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let pos_nm = marker.get("position").and_then(|p| {
            let obj = p.as_object()?;
            let x = match obj.get("x_nm") {
                Some(v) => parse_nm_i64(v)?,
                None => 0,
            };
            let y = match obj.get("y_nm") {
                Some(v) => parse_nm_i64(v)?,
                None => 0,
            };
            Some([x, y])
        });
        let pos_mm = pos_nm.map(|[x, y]| [x as f64 / 1e6, y as f64 / 1e6]);
        let layer = marker
            .get("layer")
            .and_then(Value::as_str)
            .and_then(proto_board_layer_name);
        let sheet_path = marker
            .get("sheet_specific_path")
            .and_then(parse_proto_sheet_path)
            .or_else(|| marker.get("main_item_sheet_path").and_then(parse_proto_sheet_path))
            .or_else(|| marker.get("aux_item_sheet_path").and_then(parse_proto_sheet_path));
        return Some(ExclusionRule {
            error_type,
            items,
            pos_mm,
            pos_nm,
            layer,
            sheet_path,
        });
    }
    // Legacy KiCad 8/9 pipe-delimited exclusion string: "type|x_nm|y_nm|uuid1|uuid2"
    let s = entry.as_str()?;
    let mut parts = s.split('|');
    let error_type = normalize_error_type(parts.next()?);
    if error_type.is_empty() {
        return None;
    }
    let x_raw = parts.next().and_then(|p| p.trim().parse::<i64>().ok());
    let y_raw = parts.next().and_then(|p| p.trim().parse::<i64>().ok());
    let x_mm = x_raw.map(|n| n as f64 / 1e6);
    let y_mm = y_raw.map(|n| n as f64 / 1e6);
    let items: Vec<String> = parts
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect();
    Some(ExclusionRule {
        error_type,
        items,
        pos_mm: x_mm.zip(y_mm).map(|(x, y)| [x, y]),
        pos_nm: x_raw.zip(y_raw).map(|(x, y)| [x, y]),
        layer: None,
        sheet_path: None,
    })
}

impl ProjectExclusions {
    /// Parse `board.design_settings.drc_exclusions` and `erc.erc_exclusions` from a `.kicad_pro` JSON value.
    pub fn from_project_json(project: &Value) -> Self {
        let parse_list = |arr: Option<&Vec<Value>>| -> Vec<ExclusionRule> {
            arr.into_iter()
                .flatten()
                .filter_map(parse_exclusion_entry)
                .collect()
        };
        let drc = parse_list(
            project
                .pointer("/board/design_settings/drc_exclusions")
                .and_then(Value::as_array),
        );
        let erc = parse_list(
            project
                .pointer("/erc/erc_exclusions")
                .or_else(|| project.pointer("/erc/exclusions"))
                .and_then(Value::as_array),
        );
        Self { drc, erc }
    }

    /// Load exclusions from the sibling `.kicad_pro` of `doc_path` (missing or malformed file yields empty exclusions).
    pub fn load_for(doc_path: &Path) -> Self {
        let pro = doc_path.with_extension("kicad_pro");
        let Ok(bytes) = fs::read(&pro) else {
            return Self::default();
        };
        let Ok(json) = super::jsonc::parse(&bytes) else {
            return Self::default();
        };
        Self::from_project_json(&json)
    }

    /// Returns `true` if violation JSON `v` is explicitly marked excluded or matches a saved project exclusion.
    #[cfg(test)]
    pub fn is_excluded(&self, v: &Value, schematic: bool) -> bool {
        self.is_excluded_with_aliases(v, schematic, None, None)
    }

    /// Returns `true` if violation JSON `v` (optionally scoped to `sheet_path`) is excluded.
    #[cfg(test)]
    pub fn is_excluded_on_sheet(&self, v: &Value, schematic: bool, sheet_path: Option<&str>) -> bool {
        self.is_excluded_with_aliases(v, schematic, sheet_path, None)
    }

    /// Returns `true` if violation JSON `v` is excluded, resolving any renamed board layers
    /// through `layer_aliases`.
    pub fn is_excluded_with_aliases(
        &self,
        v: &Value,
        schematic: bool,
        sheet_path: Option<&str>,
        layer_aliases: Option<&BoardLayerAliases>,
    ) -> bool {
        if v["excluded"] == true || v["severity"].as_str() == Some("exclusion") {
            return true;
        }
        let rules = if schematic { &self.erc } else { &self.drc };
        if rules.is_empty() {
            return false;
        }
        let v_type = v
            .get("type")
            .or_else(|| v.get("rule"))
            .and_then(Value::as_str)
            .map(normalize_error_type)
            .unwrap_or_default();
        if v_type.is_empty() {
            return false;
        }
        let raw_layer = v
            .get("layer")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let v_layer = raw_layer.and_then(|raw| match layer_aliases {
            Some(aliases) => aliases.resolve_to_proto(raw),
            None => proto_board_layer_name(raw),
        });
        let v_sheet_path = sheet_path
            .and_then(normalize_sheet_path_str)
            .or_else(|| {
                v.get("sheet_path")
                    .and_then(Value::as_str)
                    .and_then(normalize_sheet_path_str)
            })
            .or_else(|| {
                v.get("items")
                    .and_then(Value::as_array)?
                    .first()?
                    .get("sheet_path")
                    .and_then(Value::as_str)
                    .and_then(normalize_sheet_path_str)
            });
        let v_items_sorted = sorted_non_nil_uuids(
            v.get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|i| i.get("uuid").and_then(Value::as_str)),
        );
        let v_pos_exact_nm = v.get("at_nm").and_then(|a| {
            let arr = a.as_array()?;
            Some([arr.first()?.as_i64()?, arr.get(1)?.as_i64()?])
        });
        let v_pos_top_nm = v.get("pos").and_then(|p| {
            let x = (p.get("x")?.as_f64()? * 1e6).round() as i64;
            let y = (p.get("y")?.as_f64()? * 1e6).round() as i64;
            Some([x, y])
        });
        let v_pos = v
            .get("pos")
            .and_then(|p| Some([p.get("x")?.as_f64()?, p.get("y")?.as_f64()?]))
            .or_else(|| {
                v.get("items")
                    .and_then(Value::as_array)?
                    .first()?
                    .get("pos")
                    .and_then(|p| Some([p.get("x")?.as_f64()?, p.get("y")?.as_f64()?]))
            });

        rules.iter().any(|rule| {
            if rule.error_type != v_type {
                return false;
            }
            if !schematic && rule.error_type != "unconnected_items" {
                if let Some(rl) = rule.layer.as_deref() {
                    if raw_layer.is_some() && v_layer.as_deref() != Some(rl) {
                        return false;
                    }
                }
            }
            if schematic {
                if let (Some(rsp), Some(vsp)) = (rule.sheet_path.as_deref(), v_sheet_path.as_deref()) {
                    if rsp != vsp {
                        return false;
                    }
                }
            }
            let pos_matches = |require_pos: bool| -> bool {
                if let (Some(rnm), Some(vnm)) = (rule.pos_nm, v_pos_exact_nm) {
                    return rnm == vnm;
                }
                if !schematic || !rule.items.is_empty() {
                    if let (Some(rnm), Some(vnm)) = (rule.pos_nm, v_pos_top_nm) {
                        return rnm == vnm;
                    }
                }
                match (rule.pos_mm, v_pos) {
                    (Some(rp), Some(vp)) => (rp[0] - vp[0]).hypot(rp[1] - vp[1]) <= 0.05,
                    _ => !require_pos,
                }
            };
            if !rule.items.is_empty() {
                // Compare non-nil item UUIDs with multiplicity preserved (order-independent),
                // matching KiCad's `ToProto` / `GetSortKey()` for repeated-item markers like
                // split-island `unconnected_items` or `invalid_outline`.
                if sorted_non_nil_uuids(rule.items.iter().map(String::as_str)) != v_items_sorted {
                    return false;
                }
                pos_matches(false)
            } else {
                pos_matches(true)
            }
        })
    }
}

impl Report {
    /// Markers for `kiapi.backplane.embed.GetMarkers`, read directly from the raw report JSON
    /// so `type`, `severity`, `excluded`, `items` UUIDs, `sheet_path`, `rule`, `layer`, `group`,
    /// and exclusion `comment` survive without UI-list flattening.
    pub fn embed_markers(&self) -> Vec<Value> {
        let layer_aliases = (!self.schematic).then(|| BoardLayerAliases::from_board_text(&self.text));
        let board_uuids = (!self.schematic).then(|| collect_board_item_uuids(&self.text));
        let mut out = Vec::new();
        let mut push_one = |v: &Value, group: &str, sheet_path: &str| {
            let excluded = v["excluded"].as_bool().unwrap_or(false)
                || self.exclusions.is_excluded_with_aliases(
                    v,
                    self.schematic,
                    self.schematic.then_some(sheet_path),
                    layer_aliases.as_ref(),
                );
            let raw_layer = v["layer"]
                .as_str()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let canonical_layer = if !self.schematic {
                raw_layer.and_then(|raw| {
                    layer_aliases
                        .as_ref()
                        .and_then(|a| a.resolve_to_canonical(raw))
                })
            } else {
                None
            };
            let layer_unresolvable =
                !self.schematic && raw_layer.is_some() && canonical_layer.is_none();
            let raw_sev = v["severity"].as_str().unwrap_or("error");
            let severity = if excluded {
                "exclusion"
            } else if raw_sev == "warning" {
                "warning"
            } else {
                "error"
            };
            let items = v["items"].as_array();
            let pos_from_nm = |node: &Value| -> Option<(i64, i64)> {
                let arr = node.get("at_nm")?.as_array()?;
                Some((arr.first()?.as_i64()?, arr.get(1)?.as_i64()?))
            };
            let pos_from_mm = |node: &Value| -> Option<(i64, i64)> {
                let p = node.get("pos")?;
                let x = (p["x"].as_f64()? * 1e6).round() as i64;
                let y = (p["y"].as_f64()? * 1e6).round() as i64;
                Some((x, y))
            };
            let exact_pos = pos_from_nm(v).or_else(|| pos_from_mm(v));
            let (x_nm, y_nm) = exact_pos
                .or_else(|| items.and_then(|arr| arr.first()).and_then(|i| pos_from_nm(i).or_else(|| pos_from_mm(i))))
                .unwrap_or((0, 0));
            let marker_pos_nm = exact_pos.map(|(x, y)| json!([x, y]));
            let item_uuids: Vec<String> = items
                .into_iter()
                .flatten()
                .filter_map(|i| i["uuid"].as_str().filter(|u| !u.is_empty()).map(str::to_owned))
                .collect();
            let items_missing_from_board = board_uuids.as_ref().is_some_and(|known| {
                item_uuids.iter().any(|u| {
                    let trimmed = u.trim();
                    !trimmed.is_empty()
                        && !trimmed.eq_ignore_ascii_case(NIL_UUID)
                        && !known.contains(&trimmed.to_ascii_lowercase())
                })
            });
            let items_detail: Vec<Value> = items
                .into_iter()
                .flatten()
                .map(|i| {
                    let (ix, iy) = pos_from_nm(i).or_else(|| pos_from_mm(i)).unwrap_or((0, 0));
                    let desc = i["description"]
                        .as_str()
                        .or_else(|| i["text"].as_str())
                        .unwrap_or("");
                    let item_sheet = i["sheet_path"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(sheet_path);
                    json!({
                        "uuid": i["uuid"].as_str().unwrap_or(""),
                        "description": desc,
                        "x_nm": ix,
                        "y_nm": iy,
                        "sheet_path": item_sheet,
                    })
                })
                .collect();
            out.push(json!({
                "type": v["type"].as_str().unwrap_or(""),
                "severity": severity,
                "excluded": excluded,
                "message": v["description"].as_str().unwrap_or(""),
                "x_nm": x_nm,
                "y_nm": y_nm,
                "marker_pos_nm": marker_pos_nm,
                "items": item_uuids,
                "items_missing_from_board": items_missing_from_board,
                "items_detail": items_detail,
                "sheet_path": sheet_path,
                "rule": v["rule"].as_str().unwrap_or(""),
                "layer": v["layer"].as_str().unwrap_or(""),
                "canonical_layer": canonical_layer,
                "layer_unresolvable": layer_unresolvable,
                "group": group,
                "comment": v["comment"].as_str().unwrap_or(""),
                "unresolved_sheet_path": v["unresolved_sheet_path"].as_str().unwrap_or(""),
            }));
        };
        if self.schematic {
            for sheet in self.data["sheets"].as_array().into_iter().flatten() {
                let sheet_path = sheet["uuid_path"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .or_else(|| sheet["path"].as_str())
                    .unwrap_or("/");
                for v in sheet["violations"].as_array().into_iter().flatten() {
                    push_one(v, "violation", sheet_path);
                }
            }
        } else {
            for (key, group) in [
                ("violations", "violation"),
                ("unconnected_items", "unconnected"),
                ("schematic_parity", "parity"),
            ] {
                for v in self.data[key].as_array().into_iter().flatten() {
                    push_one(v, group, "");
                }
            }
        }
        out
    }
}

impl Document {
    pub fn start_check(&mut self) -> Result<Check, String> {
        let mut check = Check {
            text: self.text()?,
            path: self.path().to_owned(),
            revision: self.engine.revision(),
            shown: self.shown_copy(),
            project_dir: self.engine.shown_project_dir().map(Path::to_owned),
            parity: false,
            open_sheets: HashMap::new(),
            open_stamps: HashMap::new(),
        };
        // A board by itself needs none of them.
        if check.path.extension().is_some_and(|e| e == "kicad_sch") {
            check.take_open_sheets()?;
        }
        Ok(check)
    }
    /// Whether the document or any consumed schematic sheet has changed since the check began, or may have when
    /// the engine cannot tell.
    pub fn outdates(&self, report: &Report) -> bool {
        self.changed_since(report.revision)
            || Self::deps_outdated(&report.consumed_deps)
            || Self::changed_apart(&report.consumed_deps, true) != Some(false)
    }
    /// Whether an agent has changed one of the sheets read from disk while nobody has it open. `None` when the
    /// engine cannot tell, or without `wait` when an agent is at work.
    pub(crate) fn changed_apart(deps: &[SheetStamp], wait: bool) -> Option<bool> {
        let from_disk: Vec<_> = deps.iter().filter(|d| d.1.is_none() && d.0.extension().is_some_and(|e| e == "kicad_sch")).map(|d| &d.0).collect();
        if from_disk.is_empty() {
            return Some(false);
        }
        let _turn = if wait { agents::person() } else { agents::person_now()? };
        let apart = super::unsaved_apart().ok()?;
        Some(apart.iter().any(|f| from_disk.contains(&&normalize_sheet_path(f))))
    }
    /// Whether any consumed sheet dependency has changed, disappeared, been replaced by a new
    /// handle, or (if previously disk-only) changed on disk or been opened and edited since the check began.
    pub(crate) fn deps_outdated(deps: &[SheetStamp]) -> bool {
        deps_outdated(deps)
    }
    pub fn changed_since(&self, revision: u64) -> bool {
        revision != self.engine.revision()
    }
    pub fn markers(&mut self, report: &Report) -> Result<Vec<Marker>, String> {
        markers_filtered(self, report, false)
    }
    /// Violations from `report` suppressed by `.kicad_pro` DRC/ERC exclusions.
    pub fn excluded_markers(&mut self, report: &Report) -> Result<Vec<Marker>, String> {
        markers_filtered(self, report, true)
    }
}

impl Check {
    /// The other open schematics as they stand. An error when what an agent has in one cannot be read now.
    fn take_open_sheets(&mut self) -> Result<(), String> {
        let _turn = agents::person();
        for (path, origin) in super::schematics_beside(&self.path) {
            let key = normalize_sheet_path(&path);
            self.open_sheets.insert(key.clone(), super::text_of(&path)?);
            // Reading can take over what an agent has, which is a newer revision.
            self.open_stamps.insert(key, (origin.handle(), origin.revision()?));
        }
        Ok(())
    }
    /// Compared with the schematic too. That is read as it is open or on disk, so it is refused while an agent has
    /// changed a sheet that nobody has open.
    pub fn with_parity(mut self, parity: bool) -> Result<Self, String> {
        if parity {
            super::blood::sheets_ready(&self.path)?;
            self.take_open_sheets()?;
        }
        self.parity = parity;
        Ok(self)
    }
    pub fn run(self) -> Result<Report, String> {
        self.run_until(&Stop::default())
    }
    /// Ends with "Cancelled" soon after `stop` is asked. KiCad's CLI is ended with it.
    pub fn run_until(self, stop: &Stop) -> Result<Report, String> {
        run(self, stop)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum HostOs {
    Linux,
    MacOs,
    Windows,
}

impl HostOs {
    fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::MacOs
        } else if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

fn parse_kicad10_version(p: &Path) -> Option<(u32, u32)> {
    let (major, minor) = p.file_name()?.to_str()?.split_once('.')?;
    let version = (major.parse::<u32>().ok()?, minor.parse::<u32>().ok()?);
    (version.0 == 10 && p.join("sym-lib-table").is_file()).then_some(version)
}

fn parse_version_dir(p: &Path) -> Option<Vec<u32>> {
    let name = p.file_name()?.to_str()?;
    let parts: Option<Vec<u32>> = name.split('.').map(|s| s.parse::<u32>().ok()).collect();
    parts.filter(|v| !v.is_empty())
}

fn push_versioned_share_kicad(out: &mut Vec<PathBuf>, root: &Path) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<(Vec<u32>, PathBuf)> = entries
        .filter_map(|e| {
            let path = e.ok()?.path();
            let ver = parse_version_dir(&path)?;
            Some((ver, path.join("share").join("kicad")))
        })
        .collect();
    dirs.sort_by(|a, b| b.0.cmp(&a.0));
    out.extend(dirs.into_iter().map(|(_, p)| p));
}

/// KiCad's settings and data folders, which hold the library tables.
pub(super) fn home() -> Option<(PathBuf, PathBuf)> {
    home_for(
        HostOs::current(),
        &|name| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        },
        &kicad_blood_sys::runtime_dirs(),
    )
}

fn home_for(
    os: HostOs,
    var: &dyn Fn(&str) -> Option<PathBuf>,
    runtime: &[PathBuf],
) -> Option<(PathBuf, PathBuf)> {
    let mut settings_roots: Vec<PathBuf> = Vec::new();
    if let Some(cfg) = var("KICAD_CONFIG_HOME") {
        settings_roots.push(cfg);
    } else {
        match os {
            HostOs::MacOs => {
                if let Some(h) = var("HOME") {
                    settings_roots.push(h.join("Library/Preferences/kicad"));
                }
                if let Some(base) = var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config"))) {
                    settings_roots.push(base.join("kicad"));
                }
            }
            HostOs::Windows => {
                if let Some(appdata) = var("APPDATA") {
                    settings_roots.push(appdata.join("kicad"));
                }
                if let Some(profile) = var("USERPROFILE") {
                    settings_roots.push(profile.join("AppData/Roaming/kicad"));
                }
            }
            HostOs::Linux => {
                if let Some(base) = var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config"))) {
                    settings_roots.push(base.join("kicad"));
                }
            }
        }
    }
    let settings = settings_roots
        .into_iter()
        .filter_map(|root| {
            fs::read_dir(root)
                .ok()?
                .filter_map(|e| Some(e.ok()?.path()))
                .filter(|p| parse_kicad10_version(p).is_some())
                .max_by_key(|p| parse_kicad10_version(p))
        })
        .next()?;

    let mut data_candidates: Vec<PathBuf> = Vec::new();
    if let Some(p) = var("KICAD10_SYMBOL_DIR").and_then(|p| p.parent().map(Path::to_path_buf)) {
        data_candidates.push(p);
    }
    for key in ["KICAD_CLI", "BACKPLANE_KICAD_CLI"] {
        if let Some(root) = var(key).and_then(|p| p.parent()?.parent().map(Path::to_path_buf)) {
            data_candidates.push(root.join("share/kicad"));
            data_candidates.push(root.join("SharedSupport"));
        }
    }
    for key in ["BACKPLANE_KICAD_DIR", "KICAD_DATA_DIR"] {
        if let Some(base) = var(key) {
            data_candidates.push(base.clone());
            data_candidates.push(base.join("share/kicad"));
        }
    }
    let platform = match os {
        HostOs::Linux => HostPlatform::Linux,
        HostOs::MacOs => HostPlatform::MacOs,
        HostOs::Windows => HostPlatform::Windows,
    };
    for dir in runtime {
        data_candidates.push(dir.join("share/kicad"));
        data_candidates.push(dir.join("../share/kicad"));
    }
    let own = managed_runtimes(platform, &|k| Some(var(k)?.to_string_lossy().into_owned()));
    data_candidates.extend(own.into_iter().map(|r| r.join("share/kicad")));
    match os {
        HostOs::Linux => {
            data_candidates.push(PathBuf::from("/usr/share/kicad"));
            data_candidates.push(PathBuf::from("/usr/local/share/kicad"));
        }
        HostOs::MacOs => {
            data_candidates.push(PathBuf::from("/Applications/KiCad/KiCad.app/Contents/SharedSupport"));
            if let Some(h) = var("HOME") {
                data_candidates.push(h.join("Applications/KiCad/KiCad.app/Contents/SharedSupport"));
            }
        }
        HostOs::Windows => {
            for key in ["ProgramFiles", "ProgramFiles(x86)"] {
                if let Some(pf) = var(key) {
                    push_versioned_share_kicad(&mut data_candidates, &pf.join("KiCad"));
                }
            }
        }
    }
    let data = data_candidates
        .into_iter()
        .find(|p| p.join("symbols").is_dir() && p.join("footprints").is_dir())?;
    Some((settings, data))
}

fn kiprjmod_dir(dir: &Path) -> String {
    let clean = super::agents::strip_verbatim_prefix(dir.to_path_buf());
    clean
        .to_string_lossy()
        .replace('\\', "/")
        .replace('"', "\\\"")
}

/// Convert a `SchRunErc` dispatch reply into the CLI report JSON shape, preserving violation
/// `at_nm`, item `description`/`at_nm`, and `sheet_uuid_path`.
fn blood_erc_to_report_json(reply: &Value) -> Option<Value> {
    if reply["ok"] != true {
        return None;
    }
    let mut sheets = vec![json!({ "path": "/", "violations": [] })];
    for v in reply["violations"].as_array()? {
        let mut items = Vec::new();
        for i in v["items"].as_array()? {
            let mm = |axis: usize| Some(i["at_nm"][axis].as_f64()? / 1e6);
            items.push(json!({
                "uuid": i["uuid"],
                "description": i["text"],
                "at_nm": i["at_nm"],
                "pos": { "x": mm(0)?, "y": mm(1)? },
                "sheet_path": i["sheet_path"],
            }));
        }
        let found = json!({
            "type": v.get("type").or_else(|| v.get("code")).or_else(|| v.get("rule")).cloned().unwrap_or(Value::Null),
            "severity": v["severity"],
            "description": v["message"],
            "excluded": v["excluded"],
            "comment": v["comment"],
            "unresolved_sheet_path": v["unresolved_sheet_path"],
            "at_nm": v["at_nm"],
            "items": items
        });
        let uuid_path = v["sheet_uuid_path"].as_str().unwrap_or("");
        let at = if !uuid_path.is_empty() {
            sheets.iter().position(|s| s["uuid_path"] == uuid_path)
        } else {
            sheets.iter().position(|s| s["path"] == v["sheet_path"])
        };
        let at = at.unwrap_or_else(|| {
            sheets.push(json!({ "path": v["sheet_path"], "uuid_path": uuid_path, "violations": [] }));
            sheets.len() - 1
        });
        sheets[at]["violations"].as_array_mut()?.push(found);
    }
    Some(json!({ "sheets": sheets }))
}

/// Blood's ERC, in the shape of the CLI's report. `None` when it cannot check all the CLI would.
fn blood_erc(
    root: &Path,
    text: &str,
    open_sheets: &HashMap<PathBuf, String>,
    alias_texts: &HashMap<PathBuf, String>,
) -> Option<Value> {
    blood_erc_with(root, text, open_sheets, alias_texts, Some(home()?)).ok()
}
/// Without `libraries` nothing is compared with them.
fn blood_erc_with(
    root: &Path,
    text: &str,
    open_sheets: &HashMap<PathBuf, String>,
    alias_texts: &HashMap<PathBuf, String>,
    libraries: Option<(PathBuf, PathBuf)>,
) -> Result<Value, String> {
    let mut texts = serde_json::Map::new();
    texts.insert(root.to_str().ok_or("Invalid path")?.to_owned(), Value::String(text.to_owned()));
    for (p, t) in alias_texts.iter().chain(open_sheets.iter()) {
        if let Some(key) = p.to_str() {
            texts.entry(key.to_owned()).or_insert_with(|| Value::String(t.clone()));
        }
    }
    let mut input = json!({ "path": root, "texts": Value::Object(texts) });
    if let Some((config, data)) = libraries {
        input["libraries"] = json!({ "config": config, "data": data });
    }
    let reply = blood::dispatch("SchRunErc", &input)?;
    blood_erc_to_report_json(&reply).ok_or_else(|| refusal(&reply))
}

/// Why the engine did not check a file.
fn refusal(reply: &Value) -> String {
    let why = reply["error"].as_str().unwrap_or("the engine gave no report");
    match reply["file"].as_str() {
        Some(file) => format!("{file}: {why}"),
        None => why.to_owned(),
    }
}

/// `home`, or for someone who never started a KiCad the libraries of Blood's own runtime with the tables of its
/// template folder, as `blood-kicad-cli` takes them.
fn home_or_packaged() -> Option<(PathBuf, PathBuf)> {
    home().or_else(|| packaged_home(&kicad_blood_sys::runtime_dirs()))
}
fn packaged_home(runtime: &[PathBuf]) -> Option<(PathBuf, PathBuf)> {
    runtime
        .iter()
        .flat_map(|dir| ["share/kicad", "../share/kicad", "../SharedSupport"].map(|data| dir.join(data)))
        .find(|data| data.join("template/sym-lib-table").is_file() || data.join("template/fp-lib-table").is_file())
        .map(|data| (data.join("template"), data))
}

/// A `PcbRunDrc` reply in the shape of the CLI's report. It names the items but not where each is: they are given
/// the place of the finding.
fn blood_drc_to_report_json(reply: &Value) -> Option<Value> {
    if reply["ok"] != true {
        return None;
    }
    let (mut violations, mut unconnected) = (vec![], vec![]);
    for v in reply["violations"].as_array()? {
        let mm = |axis: usize| Some(v["at_nm"][axis].as_f64()? / 1e6);
        let pos = json!({ "x": mm(0)?, "y": mm(1)? });
        let items: Vec<Value> = v["uuids"].as_array()?.iter().map(|id| json!({ "uuid": id, "description": "", "pos": pos })).collect();
        let found = json!({
            "type": v["code"],
            "severity": v["severity"],
            "description": v["message"].as_str()?,
            "excluded": v["excluded"] == true,
            "layer": v["layer"],
            "pos": pos,
            "at_nm": v["at_nm"],
            "items": items,
        });
        if v["code"] == "unconnected_items" { unconnected.push(found) } else { violations.push(found) }
    }
    Some(json!({
        "coordinate_units": "mm",
        "violations": violations,
        "unconnected_items": unconnected,
        "schematic_parity": [],
        "not_checked": reply["not_checked"],
    }))
}

/// Blood's DRC of a board as it is open, with the project and the rules beside its file. It does not compare the
/// board with its schematic.
fn blood_drc(board: &Path, text: &str) -> Result<Value, String> {
    let mut input = json!({ "path": board, "text": text });
    if let Some((config, data)) = home_or_packaged() {
        input["library_root"] = json!(data);
        // One that is not there stands for KiCad's own.
        let table = config.join("fp-lib-table");
        if table.is_file() {
            input["global_table"] = json!(table);
        }
    }
    readable_rules(board, text)?;
    let reply = blood::dispatch("PcbRunDrc", &input)?;
    blood_drc_to_report_json(&reply).ok_or_else(|| refusal(&reply))
}

/// The check takes custom rules that cannot be read for none at all. KiCad and its CLI then check nothing and say why.
fn readable_rules(board: &Path, text: &str) -> Result<(), String> {
    struct Open(u64);
    impl Drop for Open {
        fn drop(&mut self) {
            unsafe { blood::api().kb_doc_close(self.0) };
        }
    }
    let refused = |why: String| format!("DRC incomplete: could not compile custom design rules. {why}");
    let rules = match std::fs::read(board.with_extension("kicad_dru")) {
        Ok(rules) => String::from_utf8(rules).map_err(|e| refused(e.to_string()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(refused(e.to_string())),
    };
    let mut h = 0;
    blood::status("open", unsafe { blood::api().kb_doc_open_bytes(text.as_ptr(), text.len(), &mut h) })?;
    let doc = Open(h);
    // With no name the rules are only read.
    let (op, ask) = ("ExplainConstraint", json!({ "path": board, "rule": "", "rules": rules }).to_string());
    let reply = blood::read(1 << 12, |p, n, r| unsafe { blood::api().kb_doc_engine_dispatch(doc.0, op.as_ptr(), op.len(), ask.as_ptr(), ask.len(), p, n, r) })?;
    let reply: Value = serde_json::from_slice(&reply).map_err(|e| format!("Invalid Blood answer: {e}"))?;
    if reply["ok"] == true { Ok(()) } else { Err(refused(refusal(&reply))) }
}

/// What can check a snapshot.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Checker {
    /// A `kicad-cli`.
    Kicad(PathBuf),
    /// `blood-kicad-cli`, which has the same engine as this process and compares boards with schematics too.
    Blood(PathBuf),
    /// The engine in this process, which cannot be cancelled.
    Here,
}
/// All of them, the one to ask first first. The one the person `chose` is the only one. `here`: this process could do
/// all that is asked for. Whatever `kicad-cli` is on the PATH is the last, as it can be of any age.
fn checkers(chose: Option<PathBuf>, managed: Option<PathBuf>, blood: Option<PathBuf>, here: bool) -> Vec<Checker> {
    if let Some(cli) = chose {
        return vec![Checker::Kicad(cli)];
    }
    let (managed, blood) = (managed.map(Checker::Kicad), blood.map(Checker::Blood));
    managed.into_iter().chain(blood).chain(here.then_some(Checker::Here)).chain([Checker::Kicad("kicad-cli".into())]).collect()
}
fn chosen_cli(var: &dyn Fn(&str) -> Option<std::ffi::OsString>) -> Option<PathBuf> {
    ["KICAD_CLI", "BACKPLANE_KICAD_CLI"].iter().find_map(|name| var(name).filter(|v| !v.is_empty())).map(Into::into)
}

/// Why a CLI has no report.
enum NoReport {
    /// It is not there or the system ended it, as macOS does with what it does not trust. That says nothing about
    /// the design.
    NotRun(String),
    Failed(String),
}

/// Asks them in turn. One that refused the design is believed, except that Blood may read a board that is too new
/// for the KiCad there is.
fn ask_checkers(all: &[Checker], stop: &Stop, mut ask: impl FnMut(&Checker) -> Result<Value, NoReport>) -> Result<Value, String> {
    let (mut not_run, mut failed) = (None, None);
    for checker in all {
        if failed.is_some() && !matches!(checker, Checker::Blood(_)) {
            continue;
        }
        stop.check()?;
        match ask(checker) {
            Ok(data) => return Ok(data),
            Err(why) => {
                // Not the next one after the person had enough.
                stop.check()?;
                match why {
                    NoReport::NotRun(why) => _ = not_run.get_or_insert(why),
                    NoReport::Failed(why) => _ = failed.get_or_insert(why),
                }
            }
        }
    }
    Err(failed.or(not_run).unwrap_or_else(|| "Nothing here can run this check".into()))
}

/// Runs `args` of a CLI on `input` and reads the report.
fn cli_report(cli: &Path, args: [&str; 2], parity: bool, input: &Path, report: &Path, stop: &Stop) -> Result<Value, NoReport> {
    let mut cmd = Command::new(cli);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(args);
    if parity {
        cmd.arg("--schematic-parity");
    }
    cmd.args(["--severity-all", "--format", "json", "--units", "mm", "--output"]).arg(report).arg(input);
    // What an earlier one left is not the report of this one.
    let _ = fs::remove_file(report);
    let output = progress::output(&mut cmd, stop)
        .map_err(|e| NoReport::NotRun(format!("Cannot run kicad-cli or blood-kicad-cli (set KICAD_CLI): {e}")))?;
    if !output.status.success() {
        let why = format!(
            "KiCad {} {}: {} {}",
            args[1],
            output.status,
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        return Err(if output.status.code().is_none() { NoReport::NotRun(why) } else { NoReport::Failed(why) });
    }
    let data: Value = fs::read(report)
        .map_err(|e| e.to_string())
        .and_then(|data| serde_json::from_slice(&data).map_err(|e| e.to_string()))
        .map_err(NoReport::Failed)?;
    if data["coordinate_units"] != "mm" {
        return Err(NoReport::Failed("Expected KiCad report coordinates in mm".into()));
    }
    Ok(data)
}

fn run(check: Check, stop: &Stop) -> Result<Report, String> {
    let Check {
        text,
        path,
        revision,
        shown,
        project_dir,
        parity,
        open_sheets,
        open_stamps,
    } = check;
    let within = project_of(shown.clone());
    let live = normalize_sheet_path(&path);
    let root = if live.extension().is_some_and(|e| e == "kicad_sch") {
        root_from_tree(&live, &parse(&text).map_err(|e| e.to_string())?, shown, project_dir.as_deref())?
    } else {
        live.clone()
    };
    let path = root.as_path();
    // Unsaved text of a sub-sheet goes to the CLI, whose snapshot proves that the root uses it.
    let schematic = path.extension().is_some_and(|e| e == "kicad_sch");
    let mut state = WalkState::default();
    // Keep logical sibling paths (without resolving symlinks) so repointing a symlinked
    // .kicad_pro or .kicad_dru to another target is detected by Stamp::of.
    let pro_path = path.with_extension("kicad_pro");
    state.disk_stamps.insert(pro_path.clone(), Stamp::of(&pro_path));
    state.seen.insert(pro_path);
    if !schematic {
        let dru_path = path.with_extension("kicad_dru");
        state.disk_stamps.insert(dru_path.clone(), Stamp::of(&dru_path));
        state.seen.insert(dru_path);
    }
    let exclusions = ProjectExclusions::load_for(path);
    if schematic && root == live {
        state.seen.insert(root.clone());
        state.visited_logical.insert(lexical_path(path), root.clone());
        state.stack.push(root.clone());
        let walked = collect_hierarchy_paths(path, &text, &open_sheets, &mut state);
        state.stack.pop();
        walked?;
        if let Some(data) = blood_erc(path, &text, &open_sheets, &state.alias_texts) {
            state.seen.extend(state.link_deps);
            let consumed_deps = consumed_sheet_stamps(&live, &open_stamps, &state.disk_stamps, &state.seen);
            return Ok(Report {
                data,
                text,
                root: true,
                schematic,
                exclusions,
                revision,
                within,
                project_dir,
                consumed_deps,
            });
        }
        state.visited_logical.clear();
        state.alias_texts.clear();
    }
    stop.check()?;
    let root_text = if root == live {
        None
    } else if let Some(open) = open_sheets.get(&root) {
        Some(open.clone())
    } else {
        state.disk_stamps.entry(root.clone()).or_insert_with(|| Stamp::of(path));
        Some(fs::read_to_string(path).map_err(|e| e.to_string())?)
    };
    let source = root_text.as_deref().unwrap_or(&text);
    let args = match path.extension().and_then(|s| s.to_str()) {
        Some("kicad_pcb") => ["pcb", "drc"],
        Some("kicad_sch") => ["sch", "erc"],
        _ => return Err("Checks require a board or schematic".into()),
    };
    let dir = std::env::temp_dir().join(format!("kicad-blood-check-{}", uuid().text()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(&dir).map_err(|e| e.to_string())?;
    let _scratch = Scratch(dir.clone());
    let scratch = dir;
    let mirror = schematic || (args[0] == "pcb" && parity);
    let dir = if mirror {
        let mirrored = snapshot_path(&scratch, path.parent().ok_or("Missing project directory")?)?;
        fs::create_dir_all(&mirrored).map_err(|e| e.to_string())?;
        mirrored
    } else {
        scratch.clone()
    };
    let input = dir.join(path.file_name().ok_or("Missing filename")?);
    persist(&input, source.as_bytes()).map_err(|e| e.to_string())?;
    let base = path.parent().unwrap();
    for ext in ["kicad_pro", "kicad_dru"] {
        let from = path.with_extension(ext);
        if from.try_exists().map_err(|e| e.to_string())? {
            fs::copy(from, input.with_extension(ext)).map_err(|e| e.to_string())?;
        }
    }
    if args[0] == "pcb" && parity {
        let sch = path.with_extension("kicad_sch");
        let sch_canon = normalize_sheet_path(&sch);
        record_link_dep(&sch, &sch_canon, &mut state.disk_stamps, &mut state.link_deps);
        if open_sheets.contains_key(&sch_canon) || sch.is_file() {
            let sch_text = if let Some(open) = open_sheets.get(&sch_canon) {
                open.clone()
            } else {
                state.disk_stamps.entry(sch_canon.clone()).or_insert_with(|| Stamp::of(&sch));
                fs::read_to_string(&sch).map_err(|e| format!("{}: {e}", sch.display()))?
            };
            let staged_sch = input.with_extension("kicad_sch");
            persist(&staged_sch, sch_text.as_bytes()).map_err(|e| e.to_string())?;
            state.seen.insert(sch_canon.clone());
            state.staged.insert(staged_sch, sch_canon.clone());
            state.stack.push(sch_canon.clone());
            state.paths = crate::editors::schematic_hierarchy::SheetPaths::load(&sch_canon);
            sheets((&sch_canon, &sch_text), &open_sheets, &mut state, base, &scratch, &sch_text)?;
            if let Ok(bytes) = fs::read(input.with_extension("kicad_pro"))
                && let Ok(settings) = super::jsonc::parse(&bytes)
                && let Some(tops) = settings["schematic"]["top_level_sheets"].as_array()
            {
                for top in tops {
                    if let Some(name) = top_sheet_file(top) {
                        snapshot_sheet((&sch_canon, &sch_text), &open_sheets, &mut state, base, &scratch, &name)?;
                    }
                }
            }
            state.stack.pop();
        } else {
            state.disk_stamps.insert(sch_canon.clone(), None);
            state.seen.insert(sch_canon);
        }
    }
    for table in ["fp-lib-table", "sym-lib-table"] {
        let from = base.join(table);
        if from.try_exists().map_err(|e| e.to_string())? {
            let table_text = fs::read_to_string(from).map_err(|e| e.to_string())?;
            let parent = super::agents::strip_verbatim_prefix(
                path.canonicalize().map_err(|e| e.to_string())?,
            );
            let root = kiprjmod_dir(parent.parent().ok_or("Missing project directory")?);
            fs::write(dir.join(table), table_text.replace("${KIPRJMOD}", &root))
                .map_err(|e| e.to_string())?;
        }
    }
    if args[0] == "sch" {
        state.seen.insert(root.clone());
        state.staged.insert(input.clone(), root.clone());
        state.stack.push(root.clone());
        sheets((&live, &text), &open_sheets, &mut state, base, &scratch, source)?;
        // Only the primary project's settings supply additional top sheets.
        // Reuse the child walker so shared descendants and live edits survive.
        if let Ok(bytes) = fs::read(input.with_extension("kicad_pro"))
            && let Ok(settings) = super::jsonc::parse(&bytes)
            && let Some(tops) = settings["schematic"]["top_level_sheets"].as_array()
        {
            for top in tops {
                if let Some(name) = top_sheet_file(top) {
                    snapshot_sheet((&live, &text), &open_sheets, &mut state, base, &scratch, &name)?;
                }
            }
        }
        state.stack.pop();
        if !state.seen.contains(&live) {
            return Err("Root does not reference the live sheet".into());
        }
        if root != live {
            let mut child_open = open_sheets.clone();
            child_open.insert(live.clone(), text.clone());
            if let Some(data) = blood_erc(path, source, &child_open, &state.alias_texts) {
                state.seen.extend(state.link_deps);
                let consumed_deps = consumed_sheet_stamps(&live, &open_stamps, &state.disk_stamps, &state.seen);
                return Ok(Report {
                    data,
                    root: false,
                    text,
                    schematic,
                    exclusions,
                    revision,
                    within,
                    project_dir,
                    consumed_deps,
                });
            }
        }
    }
    let report = dir.join("report.json");
    let compares = args[0] == "pcb" && parity;
    let all = checkers(
        chosen_cli(&|name| std::env::var_os(name)),
        managed_cli(),
        crate::editors::multiboard::find_blood_cli(),
        !compares,
    );
    let data = ask_checkers(&all, stop, |checker| match checker {
        Checker::Kicad(cli) | Checker::Blood(cli) => cli_report(cli, args, compares, &input, &report, stop),
        Checker::Here if schematic => {
            let mut open = open_sheets.clone();
            open.insert(live.clone(), text.clone());
            blood_erc_with(path, source, &open, &state.alias_texts, home_or_packaged()).map_err(NoReport::Failed)
        }
        Checker::Here => blood_drc(path, source).map_err(NoReport::Failed),
    })?;
    state.seen.extend(state.link_deps);
    let consumed_deps = consumed_sheet_stamps(&live, &open_stamps, &state.disk_stamps, &state.seen);
    Ok(Report {
        data,
        root: root == live,
        text,
        schematic,
        exclusions,
        revision,
        within,
        project_dir,
        consumed_deps,
    })
}

// Copies of a project can have identical names and root UUIDs. If both
// locations are known, distinguish them while allowing aliases of one folder.
fn different_project_dirs(before: Option<&Path>, now: Option<&Path>) -> bool {
    let (Some(a), Some(b)) = (before, now) else { return false };
    a != b && !matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
}

#[test]
fn copied_project_directories_distinguish_in_flight_reports() {
    let temp = tempfile::tempdir().unwrap();
    let a = temp.path().join("main");
    let b = a.join("main");
    fs::create_dir_all(&b).unwrap();
    assert!(different_project_dirs(Some(&a), Some(&b)));
    assert!(!different_project_dirs(Some(&a), Some(&b.join(".."))));
    assert!(!different_project_dirs(None, Some(&b)));
    assert!(!different_project_dirs(Some(&a), None));
}

fn markers_filtered(doc: &mut Document, report: &Report, want_excluded: bool) -> Result<Vec<Marker>, String> {
    // A sheet has no copy until its hierarchy is read, which may be after the check began.
    if report.within.as_ref().zip(project_of(doc.shown_copy())).is_some_and(|(then, now)| *then != now)
        || different_project_dirs(report.project_dir.as_deref(), doc.engine.shown_project_dir())
    {
        return Err("The sheet was opened in another project during the check; run it again".into());
    }
    let data = &report.data;
    let layer_aliases = (!report.schematic).then(|| BoardLayerAliases::from_board_text(&report.text));
    let mut markers = Vec::new();
    let mut append = |list: &Value, group: &str, sheet_uuid_path: Option<&str>| -> Result<(), String> {
        for v in list.as_array().ok_or("Invalid KiCad violation list")? {
            let is_excl = report.exclusions.is_excluded_with_aliases(
                v,
                report.schematic,
                sheet_uuid_path,
                layer_aliases.as_ref(),
            );
            if is_excl != want_excluded {
                continue;
            }
            let mut ids = Vec::new();
            let mut at = None;
            let mut here = !group.starts_with('/') || (group == "/" && report.root);
            for i in v["items"].as_array().into_iter().flatten() {
                if let Some(uid) = i["uuid"].as_str()
                    && let Ok(id) = doc.find(uid)
                {
                    ids.push(id)
                }
                if let (Some(x), Some(y)) = (i["pos"]["x"].as_f64(), i["pos"]["y"].as_f64()) {
                    at.get_or_insert([x, y]);
                    // The first item on this sheet gives the place, if any is.
                    if !here && i["uuid"].as_str().is_some_and(|u| report.text.contains(u)) {
                        here = true;
                        at = Some([x, y]);
                    }
                }
            }
            let severity = if want_excluded {
                "excluded"
            } else if group == "unconnected" {
                "unconnected"
            } else {
                v["severity"].as_str().unwrap_or("warning")
            };
            let desc = v["description"]
                .as_str()
                .ok_or("Missing check description")?;
            let sheet = (!here).then(|| group.to_string());
            let message = if group.starts_with('/') && group != "/" {
                format!("{group} {desc}")
            } else {
                desc.to_string()
            };
            markers.push(Marker {
                at: at.unwrap_or_default(),
                severity: severity.into(),
                ids,
                message,
                sheet,
            });
        }
        Ok(())
    };
    if report.schematic {
        for sheet in data["sheets"]
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("No sheets in ERC report")?
        {
            let sheet_uuid_path = sheet["uuid_path"]
                .as_str()
                .filter(|s| !s.is_empty())
                .or_else(|| sheet["path"].as_str());
            append(
                &sheet["violations"],
                sheet["path"].as_str().unwrap_or("/"),
                sheet_uuid_path,
            )?;
        }
    } else {
        append(&data["violations"], "drc", None)?;
        append(&data["unconnected_items"], "unconnected", None)?;
        if let Some(parity) = data.get("schematic_parity") {
            append(parity, "parity", None)?;
        }
    }
    Ok(markers)
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD, matching schematic, KiCad CLI and real Blood"]
fn cli_reports() {
    let board = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap());
    for ext in ["kicad_pcb", "kicad_sch"] {
        let mut doc = Document::open(&board.with_extension(ext)).unwrap();
        let markers = doc.check().unwrap();
        eprintln!("{ext}: {} markers", markers.len());
        assert!(!doc.dirty());
    }
}

#[test]
fn a_check_needs_no_kicad() {
    let none = |_: &str| None;
    assert_eq!(chosen_cli(&none), None);
    let empty_then = |name: &str| Some(if name == "KICAD_CLI" { "" } else { "/my/kicad-cli" }.into());
    assert_eq!(chosen_cli(&empty_then), Some("/my/kicad-cli".into()));
    let path = Checker::Kicad("kicad-cli".into());
    let (kicad, blood) = (PathBuf::from("/k/bin/kicad-cli"), PathBuf::from("/b/blood-kicad-cli"));
    // With only Blood installed its program comes first, then the library, and a stray kicad-cli last.
    assert_eq!(checkers(None, None, Some(blood.clone()), true), [Checker::Blood(blood.clone()), Checker::Here, path.clone()]);
    assert_eq!(checkers(None, None, None, true), [Checker::Here, path.clone()]);
    // The library does not compare a board with its schematic, and would not say so.
    assert_eq!(checkers(None, None, Some(blood.clone()), false), [Checker::Blood(blood.clone()), path.clone()]);
    assert_eq!(checkers(None, Some(kicad.clone()), Some(blood.clone()), true)[..2], [Checker::Kicad(kicad.clone()), Checker::Blood(blood.clone())]);
    // What the person chose is not replaced behind their back.
    assert_eq!(checkers(Some("/my/cli".into()), Some(kicad), Some(blood), true), [Checker::Kicad("/my/cli".into())]);
}

#[test]
fn checkers_are_asked_until_one_answers() {
    let all = checkers(None, Some("/k".into()), Some("/b".into()), true);
    let run = |answer: &dyn Fn(&Checker) -> Result<Value, NoReport>| {
        let mut asked = vec![];
        let result = ask_checkers(&all, &Stop::default(), |c| {
            asked.push(c.clone());
            answer(c)
        });
        (result, asked)
    };
    let not_run = |c: &Checker| Err(NoReport::NotRun(format!("{c:?} is not there")));
    // None can be started but the library.
    let (data, asked) = run(&|c| if *c == Checker::Here { Ok(json!("here")) } else { not_run(c) });
    assert_eq!((data, asked.len()), (Ok(json!("here")), 3));
    let (data, asked) = run(&not_run);
    assert!(data.unwrap_err().contains("/k") && asked.len() == 4);
    // A board that is too new for that KiCad.
    let (data, asked) = run(&|c| if matches!(c, Checker::Blood(_)) { Ok(json!("blood")) } else { Err(NoReport::Failed("too new".into())) });
    assert_eq!((data, asked.len()), (Ok(json!("blood")), 2));
    // A fault in the design is told, and not lost in what checks less.
    let (data, asked) = run(&|c| Err(NoReport::Failed(format!("{c:?}: bad rules"))));
    assert!(data.unwrap_err().contains("/k") && asked == all[..2]);
    // Cancelled during the first.
    let stop = Stop::default();
    let mut asked = 0;
    let result = ask_checkers(&all, &stop, |_| {
        asked += 1;
        stop.ask();
        Err(NoReport::NotRun("ended".into()))
    });
    assert_eq!((result, asked), (Err(progress::STOPPED.into()), 1));
}

#[cfg(unix)]
#[test]
fn a_cli_that_gives_no_report_is_told_from_one_that_refuses() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (input, report) = (dir.path().join("b.kicad_pcb"), dir.path().join("report.json"));
    fs::write(&input, "(kicad_pcb)").unwrap();
    let program = |name: &str, script: &str| {
        let path = dir.path().join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let run = |cli: &Path, parity| cli_report(cli, ["pcb", "drc"], parity, &input, &report, &Stop::default());
    assert!(matches!(run(&dir.path().join("none"), false), Err(NoReport::NotRun(why)) if why.contains("blood-kicad-cli")));
    assert!(matches!(run(&program("killed", "kill -9 $$"), false), Err(NoReport::NotRun(_))));
    assert!(matches!(run(&program("refuses", "echo bad rules >&2; exit 3"), false), Err(NoReport::Failed(why)) if why.contains("bad rules")));
    // Only `blood-kicad-cli` is there, and it gets what it is asked for.
    let blood = program("blood-kicad-cli", r#"for last; do :; done; while [ "$1" != --output ]; do all="$all $1"; shift; done
printf '{"coordinate_units":"mm","violations":[],"unconnected_items":[],"asked":"%s","board":"%s"}' "$all" "$last" > "$2""#);
    let found = [dir.path().to_owned()].map(|d| d.join("blood-kicad-cli")).into_iter().find(|p| p.is_file());
    assert_eq!(found.as_deref(), Some(blood.as_path()));
    let all = checkers(None, None, found, false);
    let data = ask_checkers(&all, &Stop::default(), |c| match c {
        Checker::Kicad(cli) | Checker::Blood(cli) => cli_report(cli, ["pcb", "drc"], true, &input, &report, &Stop::default()),
        Checker::Here => panic!("not asked"),
    }).unwrap();
    assert_eq!(data["asked"], " pcb drc --schematic-parity --severity-all --format json --units mm");
    assert_eq!(data["board"], input.to_str().unwrap());
    // What that one wrote is not taken for the report of the next.
    assert!(matches!(run(&program("silent", "exit 0"), false), Err(NoReport::Failed(_))));
}

#[test]
fn the_drc_of_the_library_has_the_shape_of_a_report() {
    let reply = json!({ "ok": true, "errors": 2, "warnings": 0, "violations": [
        { "key": "a", "rev": "1", "code": "clearance", "severity": "error", "message": "Too near", "layer": "F.Cu",
          "uuids": ["u-1", "u-2"], "at_nm": [1_500_000, -2_000_000], "actual_nm": 1, "required_nm": 2, "fix_hint": null },
        { "key": "b", "rev": "1", "code": "unconnected_items", "severity": "error", "message": "Missing connection", "layer": null,
          "uuids": ["u-3"], "at_nm": [0, 0] },
        { "key": "c", "rev": "1", "code": "track_width", "severity": "warning", "excluded": true, "message": "Thin", "layer": "B.Cu",
          "uuids": ["u-4"], "at_nm": [3_000_000, 4_000_000] },
    ], "not_checked": ["schematic parity"] });
    let data = blood_drc_to_report_json(&reply).unwrap();
    assert_eq!(data["coordinate_units"], "mm");
    assert_eq!(data["not_checked"], json!(["schematic parity"]));
    assert_eq!((data["violations"].as_array().unwrap().len(), data["unconnected_items"].as_array().unwrap().len()), (2, 1));
    let report = Report {
        data,
        text: String::new(),
        root: true,
        schematic: false,
        exclusions: ProjectExclusions::default(),
        revision: 0,
        within: None,
        project_dir: None,
        consumed_deps: vec![],
    };
    assert_eq!(report.excluded_count(), 1);
    let markers = report.embed_markers();
    assert_eq!((&markers[0]["type"], &markers[0]["x_nm"], &markers[0]["y_nm"]), (&json!("clearance"), &json!(1_500_000), &json!(-2_000_000)));
    assert_eq!((&markers[0]["items"], &markers[0]["layer"]), (&json!(["u-1", "u-2"]), &json!("F.Cu")));
    assert_eq!((&markers[1]["severity"], &markers[2]["group"]), (&json!("exclusion"), &json!("unconnected")));
    let refused = json!({ "ok": false, "error": "unreadable file", "file": "/b.kicad_pcb" });
    assert!(blood_drc_to_report_json(&refused).is_none());
    assert_eq!(refusal(&refused), "/b.kicad_pcb: unreadable file");
}

#[test]
fn someone_without_a_kicad_has_the_libraries_of_the_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    let data = dir.path().join("share/kicad");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(data.join("template")).unwrap();
    assert_eq!(packaged_home(&[bin.clone()]), None);
    fs::write(data.join("template/fp-lib-table"), "(fp_lib_table)").unwrap();
    let (config, found) = packaged_home(&["/nowhere".into(), bin]).unwrap();
    assert_eq!(found.canonicalize().unwrap(), data.canonicalize().unwrap());
    assert!(config.join("fp-lib-table").is_file());
}

/// The library against its own program, which the parity tests compare with KiCad. Unsaved text is checked, and
/// neither needs a KiCad.
#[test]
#[ignore = "requires the real Blood library and blood-kicad-cli beside it"]
fn the_library_checks_what_its_program_does() {
    const BOARD: &str = r#"(kicad_pcb (version 20241229) (generator "pcbnew") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user))
        (net 0 "") (net 1 "A") (net 2 "B")
        (gr_rect (start 0 0) (end 50 50) (stroke (width 0.1) (type solid)) (fill no) (layer "Edge.Cuts") (uuid "10000000-0000-4000-8000-000000000001"))
        (segment (start 10 10) (end 30 10) (width 0.25) (layer "F.Cu") (net 1) (uuid "10000000-0000-4000-8000-000000000002"))
        (segment (start 10 10.3) (end 30 10.3) (width 0.25) (layer "F.Cu") (net 2) (uuid "10000000-0000-4000-8000-000000000003")))
"#;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("b.kicad_pcb");
    fs::write(&path, BOARD).unwrap();
    let cli = crate::editors::multiboard::find_blood_cli().expect("blood-kicad-cli beside the library");
    let theirs = cli_report(&cli, ["pcb", "drc"], false, &path, &dir.path().join("r.json"), &Stop::default()).unwrap_or_else(|e| match e { NoReport::NotRun(e) | NoReport::Failed(e) => panic!("{e}") });
    let ours = blood_drc(&path, BOARD).unwrap();
    let rows = |data: &Value, list: &str| {
        let mut all: Vec<_> = data[list].as_array().unwrap().iter().map(|v| {
            let mut ids: Vec<_> = v["items"].as_array().unwrap().iter().map(|i| i["uuid"].as_str().unwrap_or("").to_owned()).collect();
            ids.sort();
            (v["type"].as_str().unwrap().to_owned(), v["severity"].as_str().unwrap().to_owned(), v["description"].as_str().unwrap().to_owned(), ids)
        }).collect();
        all.sort();
        all
    };
    eprintln!("{:#?}\nnot checked: {}", rows(&ours, "violations"), ours["not_checked"]);
    assert!(rows(&ours, "violations").iter().any(|v| v.0 == "clearance" && v.3.len() == 2));
    for list in ["violations", "unconnected_items"] {
        assert_eq!(rows(&ours, list), rows(&theirs, list), "{list}");
    }
    // What is unsaved counts, not the file.
    let apart = BOARD.replace("10.3", "20");
    assert!(!rows(&blood_drc(&path, &apart).unwrap(), "violations").iter().any(|v| v.0 == "clearance"));
    assert!(blood_drc(&path, "(kicad_pcb (oops").is_err());
    // Rules that say nothing are refused, as by the program.
    fs::write(path.with_extension("kicad_dru"), "(version 1)\n(rule broken (constraint no_such_thing (min 1mm)))").unwrap();
    assert!(matches!(cli_report(&cli, ["pcb", "drc"], false, &path, &dir.path().join("r.json"), &Stop::default()), Err(NoReport::Failed(_))));
    assert!(blood_drc(&path, BOARD).is_err(), "{}", blood_drc(&path, BOARD).unwrap());
    // And the whole check of an open document.
    fs::remove_file(path.with_extension("kicad_dru")).unwrap();
    let mut doc = Document::open(&path).unwrap();
    let report = doc.start_check().unwrap().run().unwrap();
    assert!(doc.markers(&report).unwrap().iter().any(|m| m.ids.len() == 2 && m.severity == "error"));
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD's schematic, KiCad CLI, its libraries and real Blood"]
fn blood_erc_equals_the_cli() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap()).with_extension("kicad_sch");
    let root = path.canonicalize().unwrap();
    let text = fs::read_to_string(&root).unwrap();
    let ours = blood_erc(&root, &text, &HashMap::new(), &HashMap::new()).expect("Blood could not run the ERC");
    compare_erc(&root, &ours);
}

#[test]
#[ignore = "requires KICAD_TEST_BOARD's schematic, matching KiCad CLI and real Blood"]
fn editor_erc_equals_the_cli() {
    let path = PathBuf::from(std::env::var_os("KICAD_TEST_BOARD").unwrap()).with_extension("kicad_sch");
    let root = path.canonicalize().unwrap();
    // A child sheet exercises the CLI snapshot path against the same project oracle.
    let live = std::env::var_os("KICAD_TEST_SHEET")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.clone())
        .canonicalize()
        .unwrap();
    let mut doc = Document::open(&live).unwrap();
    let report = doc.start_check().unwrap().run().unwrap();
    let markers = doc.markers(&report).unwrap();
    assert!(!doc.dirty());
    assert!(!doc.outdates(&report));
    assert_eq!(report.root, live == root);
    assert_eq!(markers.len(), compare_erc(&root, &report.data));
    let exclusions = &report.exclusions;
    let mut rows = report.data["sheets"].as_array().unwrap().iter().flat_map(|s| {
        let sp = s["uuid_path"]
            .as_str()
            .filter(|p| !p.is_empty())
            .or_else(|| s["path"].as_str());
        s["violations"]
            .as_array()
            .unwrap()
            .iter()
            .filter(move |v| !exclusions.is_excluded_on_sheet(v, true, sp))
            .map(move |v| (s, v))
    });
    for marker in markers {
        let (sheet, violation) = rows.next().unwrap();
        assert_eq!(marker.severity, violation["severity"]);
        assert!(marker.message.ends_with(violation["description"].as_str().unwrap()));
        if let Some(remote) = marker.sheet {
            assert_eq!(remote, sheet["path"]);
        }
    }
}

#[cfg(test)]
fn compare_erc(root: &Path, ours: &Value) -> usize {
    let out = std::env::temp_dir().join(format!("erc-{}.json", uuid().text()));
    let cli = std::env::var_os("KICAD_CLI").unwrap();
    // KiCad does not find the project's library tables beside a \\?\C:\ path.
    let root = &super::agents::strip_verbatim_prefix(root.to_path_buf());
    let ran = Command::new(cli)
        .args(["sch", "erc", "--format", "json", "--units", "mm", "--output"])
        .args([out.as_path(), root.as_path()])
        .output()
        .unwrap();
    assert!(ran.status.success());
    let theirs: Value = serde_json::from_slice(&fs::read(&out).unwrap()).unwrap();
    fs::remove_file(out).unwrap();
    let list = |report: &Value| {
        let mut all = Vec::new();
        for s in report["sheets"].as_array().unwrap() {
            for v in s["violations"].as_array().unwrap() {
                if v["excluded"] == true || v["severity"].as_str() == Some("exclusion") {
                    continue;
                }
                let items: Vec<_> = v["items"].as_array().unwrap().iter().map(|i| (&i["uuid"], &i["pos"])).collect();
                all.push(format!("{} {} {} {items:?}", s["path"], v["severity"], v["description"]));
            }
        }
        all.sort();
        all
    };
    let actual = list(ours);
    let expected = list(&theirs);
    eprintln!("ERC: {} reported, {} expected", actual.len(), expected.len());
    assert_eq!(actual, expected);
    expected.len()
}

#[test]
fn project_exclusions_match_kicad10_structured_and_legacy_entries() {
    let project = json!({
        "board": {
            "design_settings": {
                "drc_exclusions": [
                    {
                        "marker": {
                            "error_type": "DRCET_LIB_FOOTPRINT_MISMATCH",
                            "items": [{ "value": "11111111-1111-4111-8111-111111111111" }],
                            "position": { "x_nm": "185840000", "y_nm": "97000000" }
                        }
                    },
                    "silk_over_copper|50000000|25000000|22222222-2222-4222-8222-222222222222"
                ]
            }
        },
        "erc": {
            "erc_exclusions": [
                {
                    "marker": {
                        "error_type": "ERCE_PIN_NOT_CONNECTED",
                        "items": [],
                        "position": { "x_nm": "10000000", "y_nm": "20000000" }
                    }
                }
            ]
        }
    });
    let excl = ProjectExclusions::from_project_json(&project);

    let drc_hit = json!({
        "type": "lib_footprint_mismatch",
        "severity": "warning",
        "items": [{ "uuid": "11111111-1111-4111-8111-111111111111", "pos": { "x": 185.84, "y": 97.0 } }]
    });
    assert!(excl.is_excluded(&drc_hit, false));

    let drc_other_uuid = json!({
        "type": "lib_footprint_mismatch",
        "severity": "warning",
        "items": [{ "uuid": "99999999-9999-4999-8999-999999999999", "pos": { "x": 185.84, "y": 97.0 } }]
    });
    assert!(!excl.is_excluded(&drc_other_uuid, false));

    let drc_legacy_hit = json!({
        "type": "silk_over_copper",
        "severity": "warning",
        "items": [{ "uuid": "22222222-2222-4222-8222-222222222222" }]
    });
    assert!(excl.is_excluded(&drc_legacy_hit, false));

    let erc_pos_hit = json!({
        "type": "pin_not_connected",
        "severity": "error",
        "pos": { "x": 10.01, "y": 20.0 },
        "items": []
    });
    assert!(excl.is_excluded(&erc_pos_hit, true));
    assert!(!excl.is_excluded(&erc_pos_hit, false));

    let explicit_flag = json!({
        "type": "clearance",
        "severity": "error",
        "excluded": true,
        "items": []
    });
    assert!(excl.is_excluded(&explicit_flag, false));
}

#[test]
fn kiprjmod_dir_strips_windows_verbatim_prefixes() {
    assert_eq!(kiprjmod_dir(Path::new(r"\\?\C:\bp\proj")), "C:/bp/proj");
    assert_eq!(
        kiprjmod_dir(Path::new(r"\\?\UNC\server\share\proj")),
        "//server/share/proj"
    );
    assert_eq!(kiprjmod_dir(Path::new("/home/user/proj")), "/home/user/proj");
}

#[test]
fn home_for_discovers_macos_and_windows_kicad_folders() {
    let dir = std::env::temp_dir().join(format!("kicad-blood-home-test-{}", uuid().text()));
    let _scratch = Scratch(dir.clone());

    // macOS: ~/Library/Preferences/kicad/10.99 + KiCad.app/Contents/SharedSupport
    let mac_home = dir.join("mac_home");
    let mac_cfg = mac_home.join("Library/Preferences/kicad/10.99");
    let mac_cli = dir.join("KiCad.app/Contents/MacOS/kicad-cli");
    let mac_data = dir.join("KiCad.app/Contents/SharedSupport");
    fs::create_dir_all(&mac_cfg).unwrap();
    fs::write(mac_cfg.join("sym-lib-table"), "(sym_lib_table)").unwrap();
    fs::create_dir_all(mac_cli.parent().unwrap()).unwrap();
    fs::create_dir_all(mac_data.join("symbols")).unwrap();
    fs::create_dir_all(mac_data.join("footprints")).unwrap();

    let (cfg, data) = home_for(
        HostOs::MacOs,
        &|k| match k {
            "HOME" => Some(mac_home.clone()),
            "KICAD_CLI" => Some(mac_cli.clone()),
            _ => None,
        },
        &[],
    )
    .expect("macOS home_for should resolve Library/Preferences and SharedSupport");
    assert_eq!(cfg, mac_cfg);
    assert_eq!(data, mac_data);

    // Windows: %APPDATA%/kicad/10.99 + %ProgramFiles%/KiCad/10.99/share/kicad (preferred over 10.0)
    let win_appdata = dir.join("win_appdata");
    let win_cfg_old = win_appdata.join("kicad/10.0");
    let win_cfg_new = win_appdata.join("kicad/10.99");
    let win_pf = dir.join("win_pf");
    let win_data_old = win_pf.join("KiCad/10.0/share/kicad");
    let win_data_new = win_pf.join("KiCad/10.99/share/kicad");
    for c in [&win_cfg_old, &win_cfg_new] {
        fs::create_dir_all(c).unwrap();
        fs::write(c.join("sym-lib-table"), "(sym_lib_table)").unwrap();
    }
    for d in [&win_data_old, &win_data_new] {
        fs::create_dir_all(d.join("symbols")).unwrap();
        fs::create_dir_all(d.join("footprints")).unwrap();
    }

    let (cfg, data) = home_for(
        HostOs::Windows,
        &|k| match k {
            "APPDATA" => Some(win_appdata.clone()),
            "ProgramFiles" => Some(win_pf.clone()),
            _ => None,
        },
        &[],
    )
    .expect("Windows home_for should resolve APPDATA and highest ProgramFiles KiCad");
    assert_eq!(cfg, win_cfg_new);
    assert_eq!(data, win_data_new);
}

#[test]
#[ignore = "KICAD_TEST_FILE pointing to KiCad issue23403.kicad_sch and KiCad CLI"]
fn secondary_top_opens_its_project() {
    let root = PathBuf::from(std::env::var_os("KICAD_TEST_FILE").unwrap());
    let path = root.with_file_name("top_level_sheet_1.kicad_sch");
    let text = fs::read_to_string(&path).unwrap();
    // Simulate a live sheet after its last instance-bearing item was removed.
    let empty = "(kicad_sch (uuid s))";
    assert_eq!(root_sheet(&path, empty).unwrap(), root);
    assert_eq!(root_sheet(&root, empty).unwrap(), root);
    let shared = root.with_file_name("shared1.kicad_sch");
    assert_eq!(root_sheet(&shared, empty).unwrap(), shared);
    assert_eq!(root_sheet(&path, &text).unwrap(), root);
    // An obsolete instance from a different file must not confer membership.
    assert!(root_sheet(&root.with_file_name("unrelated.kicad_sch"), &text).is_err());
    let mut nav = crate::editors::schematic_hierarchy::HierarchyNavState::default();
    nav.load_root(&root).unwrap();
    nav.sync_open_file(&path);
    assert_eq!(nav.tree.as_ref().unwrap().count(), 4);
    assert_eq!(nav.active_instance().unwrap().1, "/ccc7e5dc-77b6-4792-b9b6-8eaa039374d5");
    let report = Check { text, path, revision: 0, shown: nav.active_instance(),
        project_dir: root.parent().map(Path::to_owned), parity: false, open_sheets: HashMap::new(), open_stamps: HashMap::new() }.run().unwrap();
    assert!(!report.root);
    let sheets = report.data["sheets"].as_array().unwrap();
    let counts: Vec<_> = sheets.iter().map(|s| (
        s["path"].as_str().unwrap(), s["violations"].as_array().unwrap().len(),
    )).collect();
    assert_eq!(counts, [
        ("/Root/", 1), ("/Root/shared1/", 2),
        ("/top_level_sheet_1/", 0), ("/top_level_sheet_1/shared1/", 0),
    ]);
}

#[test]
fn report_embed_markers_preserves_raw_fields_groups_and_all_sheets() {
    let pcb_report = Report {
        data: json!({
            "violations": [{
                "type": "clearance",
                "severity": "error",
                "description": "Clearance violation",
                "rule": "HV_Clearance",
                "layer": "F.Cu",
                "excluded": false,
                "items": [
                    { "uuid": "u-1", "pos": { "x": -12.5, "y": 4.2 } },
                    { "uuid": "u-2", "pos": { "x": 1.0, "y": 2.0 } }
                ]
            }],
            "unconnected_items": [{
                "type": "unconnected_items",
                "severity": "error",
                "description": "Unconnected items",
                "excluded": false,
                "items": [{ "uuid": "u-3", "pos": { "x": 3.0, "y": 4.0 } }]
            }],
            "schematic_parity": [{
                "type": "extra_footprint",
                "severity": "warning",
                "description": "Extra footprint",
                "excluded": true,
                "comment": "Intentional test fiducial",
                "items": [{ "uuid": "u-4", "pos": { "x": 5.0, "y": 6.0 } }]
            }]
        }),
        text: String::new(),
        root: true,
        schematic: false,
        exclusions: ProjectExclusions::default(),
        revision: 1,
        within: None,
        project_dir: None,
        consumed_deps: Vec::new(),
    };
    let pcb_markers = pcb_report.embed_markers();
    assert_eq!(pcb_markers.len(), 3);
    assert_eq!(pcb_markers[0]["type"], "clearance");
    assert_eq!(pcb_markers[0]["severity"], "error");
    assert_eq!(pcb_markers[0]["rule"], "HV_Clearance");
    assert_eq!(pcb_markers[0]["layer"], "F.Cu");
    assert_eq!(pcb_markers[0]["group"], "violation");
    assert_eq!(pcb_markers[0]["x_nm"], -12_500_000);
    assert_eq!(pcb_markers[0]["items"], json!(["u-1", "u-2"]));
    assert_eq!(pcb_markers[1]["group"], "unconnected");
    assert_eq!(pcb_markers[1]["severity"], "error");
    assert_eq!(pcb_markers[2]["group"], "parity");
    assert_eq!(pcb_markers[2]["severity"], "exclusion");
    assert_eq!(pcb_markers[2]["excluded"], true);
    assert_eq!(pcb_markers[2]["comment"], "Intentional test fiducial");

    let sch_report = Report {
        data: json!({
            "sheets": [
                {
                    "path": "/",
                    "violations": [{
                        "type": "pin_not_connected",
                        "severity": "error",
                        "description": "Pin not connected",
                        "items": [{ "uuid": "s-1", "pos": { "x": 10.0, "y": 20.0 } }]
                    }]
                },
                {
                    "path": "/Amplifier/",
                    "uuid_path": "/abcd-1234/",
                    "violations": [{
                        "type": "power_pin_not_driven",
                        "severity": "warning",
                        "description": "Power pin not driven",
                        "unresolved_sheet_path": "/removed/",
                        "items": [{ "uuid": "s-2", "pos": { "x": 30.0, "y": 40.0 } }]
                    }]
                }
            ]
        }),
        text: String::new(),
        root: true,
        schematic: true,
        exclusions: ProjectExclusions::default(),
        revision: 1,
        within: None,
        project_dir: None,
        consumed_deps: Vec::new(),
    };
    let sch_markers = sch_report.embed_markers();
    assert_eq!(sch_markers.len(), 2);
    assert_eq!(sch_markers[0]["sheet_path"], "/");
    assert_eq!(sch_markers[0]["items"], json!(["s-1"]));
    assert_eq!(sch_markers[1]["sheet_path"], "/abcd-1234/");
    assert_eq!(sch_markers[1]["unresolved_sheet_path"], "/removed/");
    assert_eq!(sch_markers[1]["severity"], "warning");
    assert_eq!(sch_markers[1]["items"], json!(["s-2"]));
}

#[test]
fn blood_erc_keeps_violation_position_and_item_details() {
    let reply = json!({
        "ok": true,
        "violations": [
            {
                "type": "pin_not_driven",
                "severity": "error",
                "message": "Input pin not driven",
                "excluded": false,
                "sheet_path": "/Sub/",
                "sheet_uuid_path": "/u-sub/",
                "at_nm": [100, 200],
                "comment": "waived in sub",
                "unresolved_sheet_path": "/lost/",
                "items": [
                    { "uuid": "i-1", "text": "Pin 1 of U1", "at_nm": [300, 400] },
                    { "uuid": "i-2", "text": "Pin 2 of U2", "at_nm": [500, 600], "sheet_path": "/u-aux/" }
                ]
            },
            {
                "type": "sheet_file_missing",
                "severity": "warning",
                "message": "Orphan warning",
                "excluded": false,
                "sheet_path": "/",
                "sheet_uuid_path": "/",
                "at_nm": [100, 200],
                "items": []
            }
        ]
    });
    let data = blood_erc_to_report_json(&reply).unwrap();
    let report = Report {
        data,
        text: String::new(),
        root: true,
        schematic: true,
        exclusions: ProjectExclusions::default(),
        revision: 1,
        within: None,
        project_dir: None,
        consumed_deps: Vec::new(),
    };
    let markers = report.embed_markers();
    assert_eq!(markers.len(), 2);
    // Violation at (100, 200) with item at (300, 400) keeps violation's (100, 200) for field 5
    // and preserves item description + (300, 400) in items_detail (field 12).
    let with_item = markers.iter().find(|m| m["type"] == "pin_not_driven").unwrap();
    assert_eq!(with_item["x_nm"], 100);
    assert_eq!(with_item["y_nm"], 200);
    assert_eq!(with_item["sheet_path"], "/u-sub/");
    assert_eq!(with_item["comment"], "waived in sub");
    assert_eq!(with_item["unresolved_sheet_path"], "/lost/");
    assert_eq!(with_item["items_detail"][0]["uuid"], "i-1");
    assert_eq!(with_item["items_detail"][0]["description"], "Pin 1 of U1");
    assert_eq!(with_item["items_detail"][0]["x_nm"], 300);
    assert_eq!(with_item["items_detail"][0]["y_nm"], 400);
    // Single-sheet item defaults to the marker's sheet_path; distinct item sheet_path is preserved.
    assert_eq!(with_item["items_detail"][0]["sheet_path"], "/u-sub/");
    assert_eq!(with_item["items_detail"][1]["uuid"], "i-2");
    assert_eq!(with_item["items_detail"][1]["sheet_path"], "/u-aux/");
    // Violation at (100, 200) with no items also keeps (100, 200).
    let no_items = markers.iter().find(|m| m["type"] == "sheet_file_missing").unwrap();
    assert_eq!(no_items["x_nm"], 100);
    assert_eq!(no_items["y_nm"], 200);
    assert_eq!(no_items["items_detail"], json!([]));
}

#[test]
fn snapshot_sheet_prefers_open_sheets_including_unsaved_new_children() {
    let temp = tempfile::tempdir().unwrap();
    let base = temp.path().join("proj");
    let scratch = temp.path().join("scratch");
    fs::create_dir_all(&base).unwrap();
    let root_path = base.join("top.kicad_sch");
    let child_path = base.join("child.kicad_sch");
    let new_child_path = base.join("unsaved_new.kicad_sch");
    let root_text = r#"(kicad_sch (sheet (property "Sheetfile" "child.kicad_sch")) (sheet (property "Sheetfile" "unsaved_new.kicad_sch")))"#;
    fs::write(&root_path, root_text).unwrap();
    fs::write(&child_path, "(kicad_sch (disk))").unwrap();
    // Intentionally do NOT write `unsaved_new.kicad_sch` to disk.

    let mut open_sheets = HashMap::new();
    open_sheets.insert(normalize_sheet_path(&child_path), "(kicad_sch (live_child))".into());
    open_sheets.insert(normalize_sheet_path(&new_child_path), "(kicad_sch (live_new))".into());

    let root_canon = normalize_sheet_path(&root_path);
    let mut state = WalkState::default();
    state.seen.insert(root_canon.clone());
    sheets((&root_canon, root_text), &open_sheets, &mut state, &base, &scratch, root_text).unwrap();

    let staged_child = snapshot_path(&scratch, &child_path).unwrap();
    let staged_new = snapshot_path(&scratch, &new_child_path).unwrap();
    assert_eq!(fs::read_to_string(staged_child).unwrap(), "(kicad_sch (live_child))");
    assert_eq!(fs::read_to_string(staged_new).unwrap(), "(kicad_sch (live_new))");

    // Case-insensitive property name, trimmed whitespace, and Windows backslash separator
    // all normalize consistently across both CLI staging and direct ERC hierarchy walk.
    let sub_dir = base.join("sub");
    fs::create_dir_all(&sub_dir).unwrap();
    let sub_child = sub_dir.join("win_child.kicad_sch");
    fs::write(&sub_child, "(kicad_sch (win_disk))").unwrap();
    let win_root_text = r#"(kicad_sch (sheet (property "SheetFile" " sub\\win_child.kicad_sch ")))"#;
    let win_scratch = temp.path().join("win_scratch");
    let mut win_stage = WalkState::default();
    sheets((&root_canon, win_root_text), &HashMap::new(), &mut win_stage, &base, &win_scratch, win_root_text).unwrap();
    assert_eq!(fs::read_to_string(snapshot_path(&win_scratch, &sub_child).unwrap()).unwrap(), "(kicad_sch (win_disk))");
    assert!(win_stage.seen.contains(&normalize_sheet_path(&sub_child)));

    let mut win_walk = WalkState::default();
    collect_hierarchy_paths(&root_path, win_root_text, &HashMap::new(), &mut win_walk).unwrap();
    assert!(win_walk.seen.contains(&normalize_sheet_path(&sub_child)));

    // Padded property key `" Sheetfile "` is not a sheet file property (matching Sexpr::sheet_file).
    let padded_root = r#"(kicad_sch (sheet (property " Sheetfile " "note.kicad_sch") (property "Sheetfile" "sub\\win_child.kicad_sch")))"#;
    let mut padded_walk = WalkState::default();
    collect_hierarchy_paths(&root_path, padded_root, &HashMap::new(), &mut padded_walk).unwrap();
    assert!(padded_walk.seen.contains(&normalize_sheet_path(&sub_child)));
    assert!(!padded_walk.seen.contains(&normalize_sheet_path(&base.join("note.kicad_sch"))));
}

#[test]
fn consumed_sheet_stamps_includes_top_level_sheets_and_disk_only_children() {
    let temp = tempfile::tempdir().unwrap();
    let proj_a = temp.path().join("a");
    let proj_b = temp.path().join("b");
    fs::create_dir_all(&proj_a).unwrap();
    fs::create_dir_all(&proj_b).unwrap();
    let root_a = proj_a.join("top.kicad_sch");
    let pro_a = proj_a.join("top.kicad_pro");
    let child_a = proj_a.join("child.kicad_sch");
    let disk_child_a = proj_a.join("disk_child.kicad_sch");
    let top2_a = proj_a.join("top2.kicad_sch");
    let other_b = proj_b.join("other.kicad_sch");
    let root_text = r#"(kicad_sch (sheet (property "Sheetfile" "child.kicad_sch")) (sheet (property "Sheetfile" "disk_child.kicad_sch")))"#;
    fs::write(&root_a, root_text).unwrap();
    fs::write(&pro_a, r#"{"schematic":{"top_level_sheets":[{"filename":"top2.kicad_sch"}]}}"#).unwrap();
    fs::write(&child_a, "(kicad_sch)").unwrap();
    fs::write(&disk_child_a, "(kicad_sch)").unwrap();
    fs::write(&top2_a, "(kicad_sch)").unwrap();
    fs::write(&other_b, "(kicad_sch)").unwrap();

    let root_key = normalize_sheet_path(&root_a);
    let child_key = normalize_sheet_path(&child_a);
    let disk_child_key = normalize_sheet_path(&disk_child_a);
    let top2_key = normalize_sheet_path(&top2_a);
    let other_key = normalize_sheet_path(&other_b);
    let open_sheets = HashMap::from([
        (child_key.clone(), "(kicad_sch)".into()),
        (top2_key.clone(), "(kicad_sch)".into()),
        (other_key.clone(), "(kicad_sch)".into()),
    ]);
    let open_stamps = HashMap::from([
        (child_key.clone(), (10, 3)),
        (top2_key.clone(), (11, 2)),
        (other_key.clone(), (12, 7)),
    ]);
    let mut state = WalkState::default();
    state.seen.insert(root_key.clone());
    collect_hierarchy_paths(&root_a, root_text, &open_sheets, &mut state).unwrap();
    let consumed = consumed_sheet_stamps(&root_key, &open_stamps, &state.disk_stamps, &state.seen);
    let disk_stamp = Stamp::of(&disk_child_a);
    assert!(disk_stamp.is_some());
    assert!(consumed.contains(&(child_key.clone(), Some((10, 3)), None)));
    assert!(consumed.contains(&(top2_key.clone(), Some((11, 2)), None)));
    assert!(consumed.contains(&(disk_child_key.clone(), None, disk_stamp)));
    assert!(!consumed.iter().any(|(p, _, _)| *p == other_key || *p == root_key));
    // An open sheet that disappeared from opened_at is outdated; an unchanged disk-only sheet is not.
    assert!(deps_outdated(&[(child_key, Some((10, 3)), None)]));
    assert!(!deps_outdated(&[(disk_child_key.clone(), None, disk_stamp)]));
    // Modifying or deleting the disk-only child marks it outdated even while closed.
    fs::write(&disk_child_a, "(kicad_sch (edited))").unwrap();
    assert!(deps_outdated(&[(disk_child_key.clone(), None, disk_stamp)]));
    fs::remove_file(&disk_child_a).unwrap();
    assert!(deps_outdated(&[(disk_child_key.clone(), None, disk_stamp)]));
    // A missing file recorded as Some(None) in disk_stamps stays None even if created before completion.
    let missing_key = normalize_sheet_path(&proj_a.join("late_child.kicad_sch"));
    let late_stamps = HashMap::from([(missing_key.clone(), None)]);
    fs::write(&missing_key, "(kicad_sch (created_late))").unwrap();
    let late_consumed = consumed_sheet_stamps(
        &root_key,
        &HashMap::new(),
        &late_stamps,
        &HashSet::from([root_key.clone(), missing_key.clone()]),
    );
    assert_eq!(late_consumed, vec![(missing_key.clone(), None, None)]);
    assert!(deps_outdated(&late_consumed));
    // Project (.kicad_pro) edit and missing->present .kicad_dru creation also mark outdated.
    let pro_key = normalize_sheet_path(&pro_a);
    let dru_key = normalize_sheet_path(&proj_a.join("top.kicad_dru"));
    let pro_stamp = Stamp::of(&pro_key);
    let mut meta_stamps = HashMap::from([
        (pro_key.clone(), pro_stamp),
        (dru_key.clone(), Stamp::of(&dru_key)),
    ]);
    let meta_deps = consumed_sheet_stamps(
        &root_key,
        &HashMap::new(),
        &meta_stamps,
        &HashSet::from([pro_key.clone(), dru_key.clone()]),
    );
    assert!(!deps_outdated(&meta_deps));
    fs::write(&pro_a, r#"{"schematic":{"top_level_sheets":[{"filename":"top2.kicad_sch"},{"filename":"top3.kicad_sch"}]}}"#).unwrap();
    assert!(deps_outdated(&meta_deps));
    meta_stamps.insert(pro_key.clone(), Stamp::of(&pro_key));
    let meta_deps_fresh_pro = consumed_sheet_stamps(
        &root_key,
        &HashMap::new(),
        &meta_stamps,
        &HashSet::from([pro_key, dru_key.clone()]),
    );
    assert!(!deps_outdated(&meta_deps_fresh_pro));
    fs::write(&dru_key, "(version 1)").unwrap();
    assert!(deps_outdated(&meta_deps_fresh_pro));
    // Parity DRC on an orphan PCB records its absent sibling schematic as None so creating it outdates parity.
    let orphan_sch = normalize_sheet_path(&proj_a.join("orphan.kicad_sch"));
    let parity_deps = consumed_sheet_stamps(
        &normalize_sheet_path(&proj_a.join("orphan.kicad_pcb")),
        &HashMap::new(),
        &HashMap::from([(orphan_sch.clone(), None)]),
        &HashSet::from([orphan_sch.clone()]),
    );
    assert!(!deps_outdated(&parity_deps));
    fs::write(&orphan_sch, "(kicad_sch)").unwrap();
    assert!(deps_outdated(&parity_deps));
    #[cfg(unix)]
    {
        let rules_a = proj_a.join("rules-a.kicad_dru");
        let rules_b = proj_a.join("rules-b.kicad_dru");
        let link_dru = proj_a.join("linked.kicad_dru");
        fs::write(&rules_a, "(version 1)").unwrap();
        fs::write(&rules_b, "(version 1) ; b").unwrap();
        std::os::unix::fs::symlink(&rules_a, &link_dru).unwrap();
        let link_stamp = Stamp::of(&link_dru);
        let link_deps = vec![(link_dru.clone(), None, link_stamp)];
        assert!(!deps_outdated(&link_deps));
        fs::remove_file(&link_dru).unwrap();
        std::os::unix::fs::symlink(&rules_b, &link_dru).unwrap();
        assert!(deps_outdated(&link_deps));

        // Repointing a symlinked sibling/child .kicad_sch also outdates without touching target A.
        let sch_a = proj_a.join("target-a.kicad_sch");
        let sch_b = proj_a.join("target-b.kicad_sch");
        let link_sch = proj_a.join("linked_child.kicad_sch");
        fs::write(&sch_a, "(kicad_sch (a))").unwrap();
        fs::write(&sch_b, "(kicad_sch (b))").unwrap();
        std::os::unix::fs::symlink(&sch_a, &link_sch).unwrap();
        let mut sch_stamps = HashMap::new();
        let mut sch_links = HashSet::new();
        let sch_actual = normalize_sheet_path(&link_sch);
        record_link_dep(&link_sch, &sch_actual, &mut sch_stamps, &mut sch_links);
        let mut sch_seen = HashSet::from([sch_actual]);
        sch_seen.extend(sch_links);
        let sch_deps = consumed_sheet_stamps(&root_key, &HashMap::new(), &sch_stamps, &sch_seen);
        assert!(!deps_outdated(&sch_deps));
        fs::remove_file(&link_sch).unwrap();
        std::os::unix::fs::symlink(&sch_b, &link_sch).unwrap();
        assert!(deps_outdated(&sch_deps));

        // Repointing a directory symlink traversed via `link/../child.kicad_sch` also outdates.
        let dir_a_sub = proj_a.join("dir_a/sub");
        let dir_b_sub = proj_a.join("dir_b/sub");
        fs::create_dir_all(&dir_a_sub).unwrap();
        fs::create_dir_all(&dir_b_sub).unwrap();
        fs::write(proj_a.join("dir_a/child.kicad_sch"), "(kicad_sch (from_a))").unwrap();
        fs::write(proj_a.join("dir_b/child.kicad_sch"), "(kicad_sch (from_b_longer))").unwrap();
        let dir_link = proj_a.join("dir_link");
        std::os::unix::fs::symlink(&dir_a_sub, &dir_link).unwrap();
        let via_parent = dir_link.join("../child.kicad_sch");
        let mut p_stamps = HashMap::new();
        let mut p_links = HashSet::new();
        let p_actual = normalize_sheet_path(&via_parent);
        record_link_dep(&via_parent, &p_actual, &mut p_stamps, &mut p_links);
        let mut p_seen = HashSet::from([p_actual]);
        p_seen.extend(p_links);
        let p_deps = consumed_sheet_stamps(&root_key, &HashMap::new(), &p_stamps, &p_seen);
        assert!(!deps_outdated(&p_deps));
        fs::remove_file(&dir_link).unwrap();
        std::os::unix::fs::symlink(&dir_b_sub, &dir_link).unwrap();
        assert!(deps_outdated(&p_deps));

        // Two symlinks to one shared open leaf both stage the live edit, and logical alias keys
        // for A/Mid and B/Mid both supply live text and walk A/Leaf + B/Leaf.
        let shared_leaf = proj_a.join("shared_leaf.kicad_sch");
        let left_link = proj_a.join("left.kicad_sch");
        let right_link = proj_a.join("right.kicad_sch");
        fs::write(&shared_leaf, "(kicad_sch (disk_leaf))").unwrap();
        std::os::unix::fs::symlink(&shared_leaf, &left_link).unwrap();
        std::os::unix::fs::symlink(&shared_leaf, &right_link).unwrap();
        let alias_root_text = r#"(kicad_sch (sheet (property "Sheetfile" "left.kicad_sch")) (sheet (property "Sheetfile" "right.kicad_sch")))"#;
        let shared_canon = normalize_sheet_path(&shared_leaf);
        let alias_open = HashMap::from([(shared_canon.clone(), "(kicad_sch (live_leaf))".into())]);
        let alias_scratch = temp.path().join("alias_scratch");
        let mut stage_state = WalkState::default();
        sheets((&root_key, alias_root_text), &alias_open, &mut stage_state, &proj_a, &alias_scratch, alias_root_text).unwrap();
        assert_eq!(fs::read_to_string(snapshot_path(&alias_scratch, &left_link).unwrap()).unwrap(), "(kicad_sch (live_leaf))");
        assert_eq!(fs::read_to_string(snapshot_path(&alias_scratch, &right_link).unwrap()).unwrap(), "(kicad_sch (live_leaf))");

        let mid_target = proj_a.join("shared_mid.kicad_sch");
        let mid_live = r#"(kicad_sch (sheet (property "Sheetfile" "leaf.kicad_sch")))"#;
        fs::write(&mid_target, "(kicad_sch (disk_mid))").unwrap();
        let dir_m1 = proj_a.join("m1");
        let dir_m2 = proj_a.join("m2");
        fs::create_dir_all(&dir_m1).unwrap();
        fs::create_dir_all(&dir_m2).unwrap();
        fs::write(dir_m1.join("leaf.kicad_sch"), "(kicad_sch (leaf1))").unwrap();
        fs::write(dir_m2.join("leaf.kicad_sch"), "(kicad_sch (leaf2))").unwrap();
        std::os::unix::fs::symlink(&mid_target, dir_m1.join("mid.kicad_sch")).unwrap();
        std::os::unix::fs::symlink(&mid_target, dir_m2.join("mid.kicad_sch")).unwrap();
        let mid_root_text = r#"(kicad_sch (sheet (property "Sheetfile" "m1/mid.kicad_sch")) (sheet (property "Sheetfile" "m2/mid.kicad_sch")))"#;
        let mid_open = HashMap::from([(normalize_sheet_path(&mid_target), mid_live.into())]);
        let mut walk_state = WalkState::default();
        collect_hierarchy_paths(&root_a, mid_root_text, &mid_open, &mut walk_state).unwrap();
        assert_eq!(walk_state.alias_texts.get(&lexical_path(&dir_m1.join("mid.kicad_sch"))).map(String::as_str), Some(mid_live));
        assert_eq!(walk_state.alias_texts.get(&lexical_path(&dir_m2.join("mid.kicad_sch"))).map(String::as_str), Some(mid_live));
        assert!(walk_state.seen.contains(&normalize_sheet_path(&dir_m1.join("leaf.kicad_sch"))));
        assert!(walk_state.seen.contains(&normalize_sheet_path(&dir_m2.join("leaf.kicad_sch"))));

        // Conflicting scratch destination: `child.kicad_sch` and `dir_link/../child.kicad_sch`
        // collapse to the same scratch file while resolving to two distinct canonical files.
        let collide_root_text = r#"(kicad_sch (sheet (property "Sheetfile" "child.kicad_sch")) (sheet (property "Sheetfile" "dir_link/../child.kicad_sch")))"#;
        let collide_scratch = temp.path().join("collide_scratch");
        let mut collide_state = WalkState::default();
        let err = sheets(
            (&root_key, collide_root_text),
            &HashMap::new(),
            &mut collide_state,
            &proj_a,
            &collide_scratch,
            collide_root_text,
        )
        .unwrap_err();
        assert!(err.contains("Conflicting sheet path"), "unexpected error: {err}");
        // Direct root ERC walk rejects the same collision in both sheet orders as well.
        let collide_rev_text = r#"(kicad_sch (sheet (property "Sheetfile" "dir_link/../child.kicad_sch")) (sheet (property "Sheetfile" "child.kicad_sch")))"#;
        for text in [collide_root_text, collide_rev_text] {
            let mut direct_state = WalkState::default();
            direct_state.visited_logical.insert(lexical_path(&root_a), root_key.clone());
            let err = collect_hierarchy_paths(&root_a, text, &HashMap::new(), &mut direct_state).unwrap_err();
            assert!(err.contains("Conflicting sheet path"), "unexpected direct error: {err}");
        }
    }

    #[test]
    fn build_and_add_project_exclusions_round_trip_for_drc_and_erc() {
        let base_pro = r#"{
            "meta": { "filename": "demo.kicad_pro", "version": 3 },
            "board": { "design_settings": { "rules": { "min_track_width": 0.2 } } },
            "erc": { "erc_exclusions": [] }
        }"#;

        // 1. Clearance omits `layer` and sets `marker_type: MT_DRC` (`pcb_marker.cpp:104-146`),
        //    and skips nil UUIDs.
        let drc_entry = build_exclusion_entry(
            "clearance",
            [12_500_000, 8_000_000],
            &[
                "00000000-0000-0000-0000-000000000000".into(),
                "11111111-1111-4111-8111-111111111111".into(),
            ],
            Some("F.Cu"),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(drc_entry["marker"]["error_type"], "DRCET_CLEARANCE");
        assert_eq!(drc_entry["marker"]["marker_type"], "MT_DRC");
        assert!(drc_entry["marker"].get("layer").is_none());
        assert_eq!(drc_entry["marker"]["items"].as_array().unwrap().len(), 1);
        let (pro_after_drc, changed) =
            add_project_exclusion_json(base_pro, &drc_entry, false).unwrap();
        assert!(changed);
        // Idempotent repeat does not duplicate.
        let (_, changed_again) =
            add_project_exclusion_json(&pro_after_drc, &drc_entry, false).unwrap();
        assert!(!changed_again);
        let parsed: Value = serde_json::from_str(&pro_after_drc).unwrap();
        // Preserves unrelated keys.
        assert_eq!(
            parsed["board"]["design_settings"]["rules"]["min_track_width"],
            0.2
        );

        // 2. Starved thermal stores `layer` (and defaults missing layer to `BL_F_Cu`), so F.Cu
        //    exclusion does NOT exclude B.Cu.
        let thermal_entry = build_exclusion_entry(
            "starved_thermal",
            [15_000_000, 9_000_000],
            &["11111111-1111-4111-8111-111111111111".into()],
            Some("F.Cu"),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(thermal_entry["marker"]["error_type"], "DRCET_STARVED_THERMAL");
        assert_eq!(thermal_entry["marker"]["marker_type"], "MT_DRC");
        assert_eq!(thermal_entry["marker"]["layer"], "BL_F_Cu");
        let thermal_default = build_exclusion_entry(
            "starved_thermal",
            [15_000_000, 9_000_000],
            &[],
            None,
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(thermal_default["marker"]["layer"], "BL_F_Cu");
        let (pro_after_thermal, _) =
            add_project_exclusion_json(&pro_after_drc, &thermal_entry, false).unwrap();
        let excl = ProjectExclusions::from_project_json(
            &serde_json::from_str::<Value>(&pro_after_thermal).unwrap(),
        );
        let thermal_f = json!({
            "type": "starved_thermal",
            "severity": "error",
            "layer": "F.Cu",
            "pos": { "x": 15.0, "y": 9.0 },
            "items": [{ "uuid": "11111111-1111-4111-8111-111111111111", "pos": { "x": 15.0, "y": 9.0 } }]
        });
        let thermal_b = json!({
            "type": "starved_thermal",
            "severity": "error",
            "layer": "B.Cu",
            "pos": { "x": 15.0, "y": 9.0 },
            "items": [{ "uuid": "11111111-1111-4111-8111-111111111111", "pos": { "x": 15.0, "y": 9.0 } }]
        });
        assert!(excl.is_excluded(&thermal_f, false));
        assert!(!excl.is_excluded(&thermal_b, false));

        // 3. Report codes that differ from proto enum names map bidirectionally, and a dangling
        //    track's far-end marker position (distinct from item pos) excludes only that end.
        let dangling = build_exclusion_entry(
            "track_dangling",
            [20_000_000, 0],
            &["33333333-3333-4333-8333-333333333333".into()],
            Some("F.Cu"),
            None,
            true,
            false,
        )
        .unwrap();
        assert_eq!(dangling["marker"]["error_type"], "DRCET_DANGLING_TRACK");
        assert_eq!(dangling["marker"]["marker_type"], "MT_DRC");
        assert!(dangling["marker"].get("layer").is_none());
        let (pro_after_dangling, _) =
            add_project_exclusion_json(&pro_after_thermal, &dangling, false).unwrap();
        let excl_dangling = ProjectExclusions::from_project_json(
            &serde_json::from_str::<Value>(&pro_after_dangling).unwrap(),
        );
        let far_end = json!({
            "type": "track_dangling",
            "severity": "warning",
            "pos": { "x": 20.0, "y": 0.0 },
            "items": [{ "uuid": "33333333-3333-4333-8333-333333333333", "pos": { "x": 0.0, "y": 0.0 } }]
        });
        let near_end = json!({
            "type": "track_dangling",
            "severity": "warning",
            "pos": { "x": 0.0, "y": 0.0 },
            "items": [{ "uuid": "33333333-3333-4333-8333-333333333333", "pos": { "x": 0.0, "y": 0.0 } }]
        });
        assert!(excl_dangling.is_excluded(&far_end, false));
        assert!(!excl_dangling.is_excluded(&near_end, false));

        // Exact nm matching: two markers 0.04 mm (40_000 nm) apart stay distinct for both
        // `at_nm` and CLI top-level `pos.{x,y}` (and custom layer names are refused).
        let exact_same = json!({
            "type": "track_dangling",
            "severity": "warning",
            "at_nm": [20_000_000, 0],
            "items": [{ "uuid": "33333333-3333-4333-8333-333333333333", "pos": { "x": 0.0, "y": 0.0 } }]
        });
        let exact_close = json!({
            "type": "track_dangling",
            "severity": "warning",
            "at_nm": [20_040_000, 0],
            "items": [{ "uuid": "33333333-3333-4333-8333-333333333333", "pos": { "x": 0.0, "y": 0.0 } }]
        });
        let cli_close = json!({
            "type": "track_dangling",
            "severity": "warning",
            "pos": { "x": 20.040, "y": 0.0 },
            "items": [{ "uuid": "33333333-3333-4333-8333-333333333333", "pos": { "x": 0.0, "y": 0.0 } }]
        });
        assert!(excl_dangling.is_excluded(&exact_same, false));
        assert!(!excl_dangling.is_excluded(&exact_close, false));
        assert!(!excl_dangling.is_excluded(&cli_close, false));

        // Protobuf JSON omits zero-valued scalar axes (e.g. `{"y_nm":"10000000"}` means (0, 10)
        // and `{}` means (0, 0)): same dangling track UUID at (0, 10) must not match (20, 10).
        let proto_zero_x = ProjectExclusions::from_project_json(&json!({
            "board": {
                "design_settings": {
                    "drc_exclusions": [{
                        "marker": {
                            "error_type": "DRCET_DANGLING_TRACK",
                            "position": { "y_nm": "10000000" },
                            "items": [{ "value": "33333333-3333-4333-8333-333333333333" }],
                            "marker_type": "MT_DRC"
                        }
                    }]
                }
            }
        }));
        let at_0_10 = json!({
            "type": "track_dangling",
            "severity": "warning",
            "pos": { "x": 0.0, "y": 10.0 },
            "items": [{ "uuid": "33333333-3333-4333-8333-333333333333", "pos": { "x": 0.0, "y": 10.0 } }]
        });
        let at_20_10 = json!({
            "type": "track_dangling",
            "severity": "warning",
            "pos": { "x": 20.0, "y": 10.0 },
            "items": [{ "uuid": "33333333-3333-4333-8333-333333333333", "pos": { "x": 0.0, "y": 10.0 } }]
        });
        assert!(proto_zero_x.is_excluded(&at_0_10, false));
        assert!(!proto_zero_x.is_excluded(&at_20_10, false));

        // Malformed / custom layer aliases are refused.
        for bad_layer in ["MyCustomPowerLayer", "In01.Cu", "User.01", "In+2.Cu", "User.+3"] {
            assert!(
                build_exclusion_entry(
                    "starved_thermal",
                    [15_000_000, 9_000_000],
                    &[],
                    Some(bad_layer),
                    None,
                    false,
                    false,
                )
                .is_err(),
                "expected {bad_layer} to be refused"
            );
        }

        // Renamed board layers (`interf_u`-style `(2 "B.Cu" signal "bottom_copper")`):
        // 1. Without aliases, an unrecognized report layer does NOT match a `BL_F_Cu` rule.
        let thermal_bottom_alias = json!({
            "type": "starved_thermal",
            "severity": "error",
            "layer": "bottom_copper",
            "pos": { "x": 15.0, "y": 9.0 },
            "items": [{ "uuid": "11111111-1111-4111-8111-111111111111", "pos": { "x": 15.0, "y": 9.0 } }]
        });
        assert!(!excl.is_excluded(&thermal_bottom_alias, false));

        // 2. With board `(layers ...)` aliases, `bottom_copper` resolves to `B.Cu` -> `BL_B_Cu`
        //    and `F.Adhesive` resolves to `F.Adhes` -> `BL_F_Adhes`.
        let interf_board = r#"(kicad_pcb
            (layers
                (0 "F.Cu" signal)
                (2 "B.Cu" signal "bottom_copper")
                (9 "F.Adhes" user "F.Adhesive")
            )
        )"#;
        let aliases = BoardLayerAliases::from_board_text(interf_board);
        assert_eq!(aliases.resolve_to_canonical("bottom_copper").as_deref(), Some("B.Cu"));
        assert_eq!(aliases.resolve_to_proto("bottom_copper").as_deref(), Some("BL_B_Cu"));
        assert_eq!(aliases.resolve_to_proto("F.Adhesive").as_deref(), Some("BL_F_Adhes"));
        assert!(!excl.is_excluded_with_aliases(&thermal_bottom_alias, false, None, Some(&aliases)));
        let b_cu_entry = build_exclusion_entry(
            "starved_thermal",
            [15_000_000, 9_000_000],
            &["11111111-1111-4111-8111-111111111111".into()],
            aliases.resolve_to_canonical("bottom_copper").as_deref(),
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(b_cu_entry["marker"]["layer"], "BL_B_Cu");
        let b_cu_excl = ProjectExclusions::from_project_json(&json!({
            "board": { "design_settings": { "drc_exclusions": [b_cu_entry] } }
        }));
        assert!(b_cu_excl.is_excluded_with_aliases(&thermal_bottom_alias, false, None, Some(&aliases)));
        assert!(!b_cu_excl.is_excluded_with_aliases(&thermal_f, false, None, Some(&aliases)));

        // 3. Ambiguous duplicate aliases and user aliases colliding with canonical names.
        let tricky_board = r#"(kicad_pcb
            (layers
                (0 "F.Cu" signal "DupName")
                (1 "In1.Cu" signal "DupName")
                (2 "In2.Cu" signal "B.Cu")
                (31 "B.Cu" signal "real_bottom")
            )
        )"#;
        let tricky = BoardLayerAliases::from_board_text(tricky_board);
        assert_eq!(tricky.resolve_to_canonical("DupName"), None);
        // `"B.Cu"` is the displayed alias of `In2.Cu` (while `B.Cu` displays as `real_bottom`).
        assert_eq!(tricky.resolve_to_canonical("B.Cu").as_deref(), Some("In2.Cu"));
        assert_eq!(tricky.resolve_to_proto("B.Cu").as_deref(), Some("BL_In2_Cu"));
        assert_eq!(tricky.resolve_to_canonical("real_bottom").as_deref(), Some("B.Cu"));

        // If `In2.Cu` aliases to `"B.Cu"` AND `B.Cu` also displays as `"B.Cu"`, it is ambiguous.
        let colliding_board = r#"(kicad_pcb
            (layers
                (2 "In2.Cu" signal "B.Cu")
                (31 "B.Cu" signal)
            )
        )"#;
        let colliding = BoardLayerAliases::from_board_text(colliding_board);
        assert_eq!(colliding.resolve_to_canonical("B.Cu"), None);
        assert_eq!(colliding.resolve_to_proto("B.Cu"), None);
        // A clearance exclusion (which carries no layer) still matches a violation on an ambiguous alias.
        let clr_on_ambiguous = json!({
            "type": "clearance",
            "severity": "error",
            "layer": "DupName",
            "pos": { "x": 12.5, "y": 8.0 },
            "items": [{ "uuid": "11111111-1111-4111-8111-111111111111", "pos": { "x": 12.5, "y": 8.0 } }]
        });
        assert!(excl.is_excluded_with_aliases(&clr_on_ambiguous, false, None, Some(&tricky)));

        // Stored-ID board walk: collects (uuid), (tstamp), (id) including nested pads,
        // skips nil UUIDs, and ignores UUIDs appearing only in group (members ...) or text.
        let id_seg = "11111111-1111-4111-8111-111111111111";
        let id_fp_tstamp = "22222222-2222-4222-8222-222222222222";
        let id_pad = "33333333-3333-4333-8333-333333333333";
        let id_group = "44444444-4444-4444-8444-444444444444";
        let id_member_only = "55555555-5555-4555-8555-555555555555";
        let id_text_only = "66666666-6666-4666-8666-666666666666";
        let id_board = format!(
            r#"(kicad_pcb
                (segment (start 0 0) (end 1 0) (uuid "{id_seg}"))
                (footprint "R_0603" (tstamp "{id_fp_tstamp}")
                    (pad "1" smd rect (uuid "{id_pad}"))
                )
                (group "G1" (id "{id_group}") (members "{id_member_only}"))
                (gr_text "{id_text_only}" (at 0 0) (uuid "00000000-0000-0000-0000-000000000000"))
            )"#
        );
        let stored_ids = collect_board_item_uuids(&id_board);
        assert!(stored_ids.contains(id_seg));
        assert!(stored_ids.contains(id_fp_tstamp));
        assert!(stored_ids.contains(id_pad));
        assert!(stored_ids.contains(id_group));
        assert!(!stored_ids.contains(id_member_only));
        assert!(!stored_ids.contains(id_text_only));
        assert!(!stored_ids.contains(NIL_UUID));

        // Repeated-item multiplicity (`[A, A]` for split-island `unconnected_items` / `invalid_outline`):
        // stale `[A]` on disk must not hide `[A, A]` locally or block adding `[A, A]`.
        let zone_u = "de1fc50a-1111-4111-8111-111111111111";
        let single_a = build_exclusion_entry(
            "unconnected_items",
            [5_000_000, 6_000_000],
            &[zone_u.into()],
            None,
            None,
            false,
            false,
        )
        .unwrap();
        let double_a = build_exclusion_entry(
            "unconnected_items",
            [5_000_000, 6_000_000],
            &[zone_u.into(), zone_u.into()],
            None,
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(double_a["marker"]["items"].as_array().unwrap().len(), 2);
        let (pro_single, ch1) = add_project_exclusion_json(base_pro, &single_a, false).unwrap();
        assert!(ch1);
        let excl_single =
            ProjectExclusions::from_project_json(&serde_json::from_str::<Value>(&pro_single).unwrap());
        let unconn_aa = json!({
            "type": "unconnected_items",
            "severity": "error",
            "pos": { "x": 5.0, "y": 6.0 },
            "items": [
                { "uuid": zone_u, "pos": { "x": 5.0, "y": 6.0 } },
                { "uuid": zone_u, "pos": { "x": 5.0, "y": 6.0 } }
            ]
        });
        assert!(!excl_single.is_excluded(&unconn_aa, false));
        let (pro_double, ch2) = add_project_exclusion_json(&pro_single, &double_a, false).unwrap();
        assert!(ch2);
        let (_, ch3) = add_project_exclusion_json(&pro_double, &double_a, false).unwrap();
        assert!(!ch3);
        let excl_double =
            ProjectExclusions::from_project_json(&serde_json::from_str::<Value>(&pro_double).unwrap());
        assert!(excl_double.is_excluded(&unconn_aa, false));

        assert_eq!(
            build_exclusion_entry("via_dangling", [0, 0], &[], None, None, true, false).unwrap()
                ["marker"]["error_type"],
            "DRCET_DANGLING_VIA"
        );
        assert_eq!(
            build_exclusion_entry(
                "copper_edge_clearance",
                [0, 0],
                &[],
                None,
                None,
                false,
                false
            )
            .unwrap()["marker"]["error_type"],
            "DRCET_EDGE_CLEARANCE"
        );

        // 4. DRC unconnected_items sets MT_RATSNEST + layer, and ignores layer when matching.
        let unconn = build_exclusion_entry(
            "unconnected_items",
            [1_000_000, 2_000_000],
            &[],
            None,
            None,
            false,
            false,
        )
        .unwrap();
        assert_eq!(unconn["marker"]["marker_type"], "MT_RATSNEST");
        assert_eq!(unconn["marker"]["layer"], "BL_F_Cu");

        // 5. ERC exclusion uses ERCET_ prefix + protobuf repeated KIID `sheet_specific_path`
        //    so repeated child-sheet instances with identical UUIDs stay independent.
        let root_u = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
        let child_a = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
        let child_b = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
        let erc_entry = build_exclusion_entry(
            "pin_not_connected",
            [10_000_000, 20_000_000],
            &["22222222-2222-4222-8222-222222222222".into()],
            None,
            Some(&format!("/{root_u}/{child_a}/")),
            false,
            true,
        )
        .unwrap();
        assert_eq!(erc_entry["marker"]["error_type"], "ERCET_PIN_NOT_CONNECTED");
        assert_eq!(
            erc_entry["marker"]["sheet_specific_path"],
            json!({ "path": [{ "value": root_u }, { "value": child_a }] })
        );
        // Human-readable sheet names (non-UUIDs) are refused cleanly.
        assert!(build_exclusion_entry(
            "pin_not_connected",
            [10_000_000, 20_000_000],
            &["22222222-2222-4222-8222-222222222222".into()],
            None,
            Some("/Power/"),
            false,
            true,
        )
        .is_err());
        // Generic warning/error and unresolved_variable without stable item UUID are refused
        // (`sch_marker.cpp:125-142` requires parent KIID + `child.text_value`).
        assert!(build_exclusion_entry("generic-warning", [0, 0], &[], None, None, true, true).is_err());
        assert!(build_exclusion_entry("generic-error", [0, 0], &[], None, None, false, true).is_err());
        assert!(build_exclusion_entry("unresolved_variable", [0, 0], &[], None, None, false, true).is_err());
        assert_eq!(
            build_exclusion_entry("power_pin_not_driven", [0, 0], &[], None, None, false, true)
                .unwrap()["marker"]["error_type"],
            "ERCET_POWERPIN_NOT_DRIVEN"
        );
        assert_eq!(
            build_exclusion_entry("pin_to_pin", [0, 0], &[], None, None, true, true).unwrap()
                ["marker"]["error_type"],
            "ERCET_PIN_TO_PIN_WARNING"
        );
        assert_eq!(
            build_exclusion_entry("pin_to_pin", [0, 0], &[], None, None, false, true).unwrap()
                ["marker"]["error_type"],
            "ERCET_PIN_TO_PIN_ERROR"
        );
        let (pro_after_erc, changed_erc) =
            add_project_exclusion_json(&pro_after_drc, &erc_entry, true).unwrap();
        assert!(changed_erc);
        let parsed_erc: Value = serde_json::from_str(&pro_after_erc).unwrap();
        let excl_erc = ProjectExclusions::from_project_json(&parsed_erc);
        let erc_v_a = json!({
            "type": "pin_not_connected",
            "severity": "error",
            "sheet_path": format!("/{root_u}/{child_a}/"),
            "items": [{ "uuid": "22222222-2222-4222-8222-222222222222", "pos": { "x": 10.0, "y": 20.0 } }]
        });
        let erc_v_b = json!({
            "type": "pin_not_connected",
            "severity": "error",
            "sheet_path": format!("/{root_u}/{child_b}/"),
            "items": [{ "uuid": "22222222-2222-4222-8222-222222222222", "pos": { "x": 10.0, "y": 20.0 } }]
        });
        assert!(excl_erc.is_excluded(&erc_v_a, true));
        assert!(!excl_erc.is_excluded(&erc_v_b, true));

        // 6. Empty/unknown codes and malformed project JSON shapes are refused cleanly.
        assert!(build_exclusion_entry("", [0, 0], &[], None, None, false, false).is_err());
        assert!(build_exclusion_entry("totally_unknown_code", [0, 0], &[], None, None, false, false).is_err());
        assert!(build_exclusion_entry("totally_unknown_code", [0, 0], &[], None, None, false, true).is_err());
        assert!(
            add_project_exclusion_json(r#"{"erc": {"erc_exclusions": "bad"}}"#, &erc_entry, true)
                .is_err()
        );
        assert!(add_project_exclusion_json(r#"{"board": 42}"#, &drc_entry, false).is_err());
    }
}
