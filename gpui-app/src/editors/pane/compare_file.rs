//! KiCad's Compare with File actions:
//! - `pcbnew.InspectionTool.CompareBoardWithFile` (`board_inspection_tool.cpp:2018-2060`)
//! - `eeschema.InspectionTool.CompareSchematicWithFile` (`sch_inspection_tool.cpp:591-645`)
//! - `eeschema.SymbolLibraryControl.CompareLibraryWithFile`
//! - `pcbnew.ModuleEditor.CompareFpLibraryWithFile` (`footprint_editor_control.cpp:734-785`)
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::resolution::{Kind as LineKind, Page, Part};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CompareKind {
    Board,
    Schematic,
    SymbolLibrary,
    FootprintLibrary,
}

impl CompareKind {
    pub(super) fn title(self) -> &'static str {
        match self {
            Self::Board => "Compare Board with File",
            Self::Schematic => "Compare Schematic with File",
            Self::SymbolLibrary => "Compare Symbol Library with File",
            Self::FootprintLibrary => "Compare Footprint Library with File",
        }
    }

    pub(super) fn prompt(self) -> &'static str {
        match self {
            Self::Board => "Choose Board to Compare With",
            Self::Schematic => "Choose Schematic to Compare With",
            Self::SymbolLibrary => "Choose Symbol Library to Compare With",
            Self::FootprintLibrary => "Choose .pretty Folder to Compare With",
        }
    }

    pub(super) fn extension(self) -> &'static str {
        match self {
            Self::Board => "kicad_pcb",
            Self::Schematic => "kicad_sch",
            Self::SymbolLibrary => "kicad_sym",
            Self::FootprintLibrary => "pretty",
        }
    }

    pub(super) fn root_key(self) -> &'static str {
        match self {
            Self::Board => "kicad_pcb",
            Self::Schematic => "kicad_sch",
            Self::SymbolLibrary => "kicad_symbol_lib",
            Self::FootprintLibrary => "footprint",
        }
    }

    pub(super) fn wrong_ext_msg(self) -> &'static str {
        match self {
            Self::Board => "Select a KiCad board file (.kicad_pcb).",
            Self::Schematic => "Select a KiCad s-expression schematic file (.kicad_sch).",
            Self::SymbolLibrary => "Select a KiCad symbol library file (.kicad_sym).",
            Self::FootprintLibrary => "Select a KiCad footprint library folder (ends with .pretty).",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct DocDiff {
    pub metadata: Vec<String>,
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub modified: Vec<String>,
}

impl DocDiff {
    pub(super) fn is_empty(&self) -> bool {
        self.metadata.is_empty()
            && self.added.is_empty()
            && self.removed.is_empty()
            && self.modified.is_empty()
    }
}

fn item_prop(node: &Sexpr, prop_name: &str, legacy_fp_kind: Option<&str>) -> String {
    for prop in node.all("property") {
        let is_private = matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
        let name_idx = if is_private { 2 } else { 1 };
        let val_idx = name_idx + 1;
        if prop
            .items()
            .get(name_idx)
            .is_some_and(|n| n.text() == prop_name)
        {
            return prop
                .items()
                .get(val_idx)
                .map(|v| v.text())
                .unwrap_or_default();
        }
    }
    if let Some(legacy) = legacy_fp_kind {
        for t in node.all("fp_text") {
            if t.arg(0) == legacy {
                return t.arg(1);
            }
        }
    }
    String::new()
}

fn describe_board_or_sch_item(node: &Sexpr) -> String {
    let k = node.key();
    match k {
        "footprint" | "module" => {
            let r = item_prop(node, "Reference", Some("reference"));
            let v = item_prop(node, "Value", Some("value"));
            let id = node.arg(0);
            match (r.is_empty(), v.is_empty()) {
                (false, false) => format!("Footprint {r} ({v}) [{id}]"),
                (false, true) => format!("Footprint {r} [{id}]"),
                (true, false) => format!("Footprint ({v}) [{id}]"),
                (true, true) => format!("Footprint [{id}]"),
            }
        }
        "symbol" => {
            let r = item_prop(node, "Reference", None);
            let v = item_prop(node, "Value", None);
            let id = node.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
            match (r.is_empty(), v.is_empty()) {
                (false, false) => format!("Symbol {r} ({v}) [{id}]"),
                (false, true) => format!("Symbol {r} [{id}]"),
                (true, false) => format!("Symbol ({v}) [{id}]"),
                (true, true) => format!("Symbol [{id}]"),
            }
        }
        "label" | "global_label" | "hierarchical_label" | "text" | "gr_text" => {
            let txt = node.arg(0);
            let short = if txt.len() > 40 {
                format!("{}...", &txt[..40])
            } else {
                txt
            };
            format!("{k} \"{short}\"")
        }
        "sheet" => {
            let name = item_prop(node, "Sheetname", None);
            let file = item_prop(node, "Sheetfile", None);
            if !name.is_empty() {
                format!("Sheet \"{name}\" ({file})")
            } else {
                format!("Sheet ({file})")
            }
        }
        _ => k.to_owned(),
    }
}

fn item_uuid_key(node: &Sexpr) -> Option<String> {
    let raw = node
        .get("uuid")
        .or_else(|| node.get("tstamp"))
        .map(|u| u.arg(0))
        .filter(|s| !s.is_empty())?;
    Some(super::export_cmp::normalize_kiid(&raw))
}

fn is_board_item_key(k: &str) -> bool {
    matches!(
        k,
        "footprint"
            | "module"
            | "segment"
            | "arc"
            | "via"
            | "zone"
            | "gr_line"
            | "gr_rect"
            | "gr_circle"
            | "gr_arc"
            | "gr_poly"
            | "gr_curve"
            | "gr_text"
            | "gr_text_box"
            | "dimension"
            | "table"
            | "image"
            | "group"
            | "constraint"
            | "target"
            | "barcode"
            | "rule_area"
    )
}

fn is_sch_item_key(k: &str) -> bool {
    matches!(
        k,
        "symbol"
            | "wire"
            | "bus"
            | "bus_entry"
            | "junction"
            | "no_connect"
            | "label"
            | "global_label"
            | "hierarchical_label"
            | "netclass_flag"
            | "sheet"
            | "polyline"
            | "rectangle"
            | "circle"
            | "arc"
            | "ellipse"
            | "ellipse_arc"
            | "bezier"
            | "text"
            | "text_box"
            | "table"
            | "image"
            | "group"
            | "rule_area"
            | "bus_alias"
    )
}

/// Structurally compare two KiCad S-expression documents (`live` vs `other`).
/// Items are matched by normalized UUID (board/schematic) or symbol name (symbol library);
/// items without UUIDs fall back to canonical S-expression multiset comparison.
pub(super) fn diff_sexpr_documents(kind: CompareKind, live: &Sexpr, other: &Sexpr) -> DocDiff {
    let mut out = DocDiff::default();

    if kind == CompareKind::SymbolLibrary {
        let mut live_syms: BTreeMap<String, String> = BTreeMap::new();
        for sym in live.all("symbol") {
            live_syms.insert(sym.arg(0), sym.compact());
        }
        let mut other_syms: BTreeMap<String, String> = BTreeMap::new();
        for sym in other.all("symbol") {
            other_syms.insert(sym.arg(0), sym.compact());
        }
        let all_names: BTreeSet<&String> = live_syms.keys().chain(other_syms.keys()).collect();
        for name in all_names {
            match (live_syms.get(name), other_syms.get(name)) {
                (Some(_), None) => out.added.push(format!("Symbol {name}")),
                (None, Some(_)) => out.removed.push(format!("Symbol {name}")),
                (Some(a), Some(b)) if a != b => out.modified.push(format!("Symbol {name}")),
                _ => {}
            }
        }
        if live.get("version").map(Sexpr::compact) != other.get("version").map(Sexpr::compact) {
            out.metadata.push(format!(
                "Library version differs (open: {}, file: {}).",
                live.get("version").map(|v| v.arg(0)).unwrap_or_default(),
                other.get("version").map(|v| v.arg(0)).unwrap_or_default()
            ));
        }
        return out;
    }

    // Metadata sections for board / schematic.
    let meta_keys: &[&str] = match kind {
        CompareKind::Board => &["version", "general", "paper", "title_block", "layers", "setup"],
        CompareKind::Schematic => &["version", "paper", "title_block", "sheet_instances"],
        CompareKind::SymbolLibrary | CompareKind::FootprintLibrary => &[],
    };
    for &mk in meta_keys {
        if live.get(mk).map(Sexpr::compact) != other.get(mk).map(Sexpr::compact) {
            out.metadata.push(format!("Section '{mk}' differs."));
        }
    }

    let is_item = match kind {
        CompareKind::Board => is_board_item_key,
        CompareKind::Schematic => is_sch_item_key,
        CompareKind::SymbolLibrary | CompareKind::FootprintLibrary => unreachable!(),
    };

    let mut live_by_id: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    let mut other_by_id: BTreeMap<(String, String), (String, String)> = BTreeMap::new();
    let mut live_anon: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut other_anon: BTreeMap<(String, String), usize> = BTreeMap::new();

    for node in live.items().iter().skip(1) {
        let k = node.key();
        if !is_item(k) {
            continue;
        }
        let canon = node.compact();
        let desc = describe_board_or_sch_item(node);
        if let Some(u) = item_uuid_key(node) {
            let group = if k == "module" { "footprint" } else { k };
            live_by_id.insert((group.to_owned(), u), (desc, canon));
        } else {
            *live_anon.entry((desc, canon)).or_default() += 1;
        }
    }
    for node in other.items().iter().skip(1) {
        let k = node.key();
        if !is_item(k) {
            continue;
        }
        let canon = node.compact();
        let desc = describe_board_or_sch_item(node);
        if let Some(u) = item_uuid_key(node) {
            let group = if k == "module" { "footprint" } else { k };
            other_by_id.insert((group.to_owned(), u), (desc, canon));
        } else {
            *other_anon.entry((desc, canon)).or_default() += 1;
        }
    }

    let all_keys: BTreeSet<&(String, String)> =
        live_by_id.keys().chain(other_by_id.keys()).collect();
    for key in all_keys {
        match (live_by_id.get(key), other_by_id.get(key)) {
            (Some((desc, _)), None) => out.added.push(desc.clone()),
            (None, Some((desc, _))) => out.removed.push(desc.clone()),
            (Some((desc, a)), Some((_, b))) if a != b => out.modified.push(desc.clone()),
            _ => {}
        }
    }
    let all_anon: BTreeSet<&(String, String)> =
        live_anon.keys().chain(other_anon.keys()).collect();
    for key in all_anon {
        let lc = live_anon.get(key).copied().unwrap_or(0);
        let oc = other_anon.get(key).copied().unwrap_or(0);
        for _ in oc..lc {
            out.added.push(key.0.clone());
        }
        for _ in lc..oc {
            out.removed.push(key.0.clone());
        }
    }

    out.added.sort();
    out.removed.sort();
    out.modified.sort();
    out
}

pub(super) fn build_compare_pages(
    kind: CompareKind,
    open_path: &Path,
    other_path: &Path,
    diff: &DocDiff,
) -> Vec<Page> {
    let mut lines: Vec<(LineKind, String)> = Vec::new();
    lines.push((LineKind::Head, kind.title().into()));
    lines.push((
        LineKind::Item,
        format!(
            "Open: {}",
            open_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| open_path.display().to_string())
        ),
    ));
    lines.push((
        LineKind::Item,
        format!(
            "Compare with: {}",
            other_path
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| other_path.display().to_string())
        ),
    ));
    lines.push((LineKind::Gap, String::new()));

    if diff.is_empty() {
        lines.push((LineKind::Text, "No differences detected.".into()));
    } else {
        if !diff.metadata.is_empty() {
            lines.push((
                LineKind::Head,
                format!("Document Metadata ({})", diff.metadata.len()),
            ));
            for m in &diff.metadata {
                lines.push((LineKind::Item, m.clone()));
            }
            lines.push((LineKind::Gap, String::new()));
        }
        if !diff.added.is_empty() {
            lines.push((
                LineKind::Head,
                format!("Added in Open Document ({})", diff.added.len()),
            ));
            for a in &diff.added {
                lines.push((LineKind::Item, format!("+ {a}")));
            }
            lines.push((LineKind::Gap, String::new()));
        }
        if !diff.removed.is_empty() {
            lines.push((
                LineKind::Head,
                format!("Removed from Open Document ({})", diff.removed.len()),
            ));
            for r in &diff.removed {
                lines.push((LineKind::Item, format!("- {r}")));
            }
            lines.push((LineKind::Gap, String::new()));
        }
        if !diff.modified.is_empty() {
            lines.push((LineKind::Head, format!("Modified ({})", diff.modified.len())));
            for m in &diff.modified {
                lines.push((LineKind::Item, format!("~ {m}")));
            }
        }
    }

    vec![Page {
        title: "Summary".into(),
        parts: vec![Part {
            name: String::new(),
            lines,
        }],
    }]
}

/// Normalize a `.kicad_pro` sibling path for same-project comparison, canonicalizing the parent
/// directory when it exists so symlinks or relative segments do not defeat the check.
pub(super) fn normalized_sibling_project(path: &Path) -> PathBuf {
    let pro = path.with_extension("kicad_pro");
    if let Ok(c) = std::fs::canonicalize(&pro) {
        return c;
    }
    if let (Some(parent), Some(name)) = (pro.parent(), pro.file_name())
        && let Ok(cparent) = std::fs::canonicalize(parent)
    {
        return cparent.join(name);
    }
    pro
}

/// True when `other_path` belongs to the same KiCad project as `active_root`
/// (`sch_inspection_tool.cpp:620-629`, `board_inspection_tool.cpp:2040-2051`).
pub(super) fn is_same_project_file(active_root: &Path, other_path: &Path) -> bool {
    normalized_sibling_project(active_root) == normalized_sibling_project(other_path)
}

/// Walk `other_root`'s schematic hierarchy along `active_kiid_path` (`/<root_uuid>/<sheet_uuid>/...`)
/// to locate the matching child sheet file (`sch_inspection_tool.cpp:705-718`), falling back to
/// `other_root` when the path is absent or unreadable.
pub(super) fn resolve_comparison_sheet_path(
    other_root: &Path,
    active_kiid_path: &str,
) -> PathBuf {
    let steps: Vec<String> = active_kiid_path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(super::export_cmp::normalize_kiid)
        .collect();
    if steps.len() <= 1 {
        return other_root.to_owned();
    }
    let mut cur_path = other_root.to_owned();
    for (idx, step) in steps[1..].iter().enumerate() {
        let Ok(text) = std::fs::read_to_string(&cur_path) else {
            return other_root.to_owned();
        };
        let Ok(tree) = sexpr::parse(&text) else {
            return other_root.to_owned();
        };
        if idx == 0
            && let Some(u) = tree.get("uuid")
            && super::export_cmp::normalize_kiid(&u.arg(0)) != steps[0]
        {
            return other_root.to_owned();
        }
        let Some(sheet_node) = tree.all("sheet").find(|s| {
            s.get("uuid")
                .is_some_and(|u| super::export_cmp::normalize_kiid(&u.arg(0)) == *step)
        }) else {
            return other_root.to_owned();
        };
        let file = item_prop(sheet_node, "Sheetfile", None);
        if file.is_empty() {
            return other_root.to_owned();
        }
        let next_path = cur_path
            .parent()
            .unwrap_or(Path::new("."))
            .join(file.replace('\\', "/"));
        if !next_path.is_file() {
            return other_root.to_owned();
        }
        cur_path = next_path;
    }
    cur_path
}

fn is_pretty_dir(path: &Path) -> bool {
    path.is_dir()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("pretty"))
}

fn is_same_dir(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => false,
    }
}

fn canonicalize_footprint_sexpr(node: &Sexpr) -> Sexpr {
    match node {
        Sexpr::Atom(raw) => {
            if !raw.starts_with('"')
                && let Ok(v) = raw.parse::<f64>()
                && v.is_finite()
            {
                sexpr::num(v)
            } else {
                Sexpr::Atom(raw.clone())
            }
        }
        Sexpr::List(items) => {
            // Preserve textual slots that KiCad's parser accepts as unquoted `DSN_NUMBER`
            // (`pcb_io_kicad_sexpr_parser.cpp:7342-7343` for pads, `:4624-4646` for `fp_text`),
            // quoting them before normalizing unquoted numeric geometry atoms.
            let quote_slot: Option<usize> = match node.key() {
                "pad" | "tags" | "descr" if matches!(items.get(1), Some(Sexpr::Atom(_))) => Some(1),
                "fp_text" => {
                    let idx = if matches!(items.get(2), Some(Sexpr::Atom(a)) if a == "locked")
                        && matches!(items.get(3), Some(Sexpr::Atom(_)))
                    {
                        3
                    } else {
                        2
                    };
                    matches!(items.get(idx), Some(Sexpr::Atom(_))).then_some(idx)
                }
                "fp_text_box" => {
                    let idx = if matches!(items.get(1), Some(Sexpr::Atom(a)) if a == "locked")
                        && matches!(items.get(2), Some(Sexpr::Atom(_)))
                    {
                        2
                    } else {
                        1
                    };
                    matches!(items.get(idx), Some(Sexpr::Atom(_))).then_some(idx)
                }
                _ => None,
            };
            if let Some(slot) = quote_slot {
                let mut out = Vec::with_capacity(items.len());
                out.extend_from_slice(&items[..slot]);
                out.push(sexpr::quote(&node.arg(slot - 1)));
                out.extend(items[slot + 1..].iter().map(canonicalize_footprint_sexpr));
                Sexpr::List(out)
            } else if node.key() == "property"
                && matches!(items.get(1), Some(Sexpr::Atom(_)))
                && matches!(items.get(2), Some(Sexpr::Atom(_)))
            {
                let mut out = Vec::with_capacity(items.len());
                out.push(items[0].clone());
                out.push(sexpr::quote(&node.arg(0)));
                out.push(sexpr::quote(&node.arg(1)));
                out.extend(items[3..].iter().map(canonicalize_footprint_sexpr));
                Sexpr::List(out)
            } else {
                Sexpr::List(items.iter().map(canonicalize_footprint_sexpr).collect())
            }
        }
    }
}

fn extract_footprint_compact(text: &str, label: &Path) -> Result<String, String> {
    let tree = sexpr::parse(text)
        .map_err(|e| format!("Cannot parse {}: {e:?}", label.display()))?;
    let fp = match tree.key() {
        "footprint" | "module" => &tree,
        "kicad_footprint_lib" => tree
            .all("footprint")
            .next()
            .ok_or_else(|| format!("{} contains no footprint.", label.display()))?,
        _ => return Err(format!("{} is not a valid .kicad_mod footprint.", label.display())),
    };
    Ok(canonicalize_footprint_sexpr(fp).compact())
}

fn list_kicad_mods(dir: &Path) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut out = BTreeMap::new();
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("Cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Cannot read entry in {}: {e}", dir.display()))?;
        let p = entry.path();
        if p.is_file()
            && p.extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("kicad_mod"))
            && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
        {
            out.insert(stem.to_owned(), p);
        }
    }
    Ok(out)
}

/// Compare two `.pretty` footprint library folders (`pcbnew.ModuleEditor.CompareFpLibraryWithFile`,
/// `footprint_editor_control.cpp:734-785`), honoring `live_override` `(stem, live_text)` for the
/// currently open footprint in `current_dir`.
pub(super) fn compare_pretty_dirs(
    current_dir: &Path,
    other_dir: &Path,
    live_override: Option<(&str, &str)>,
) -> Result<DocDiff, String> {
    if !is_pretty_dir(current_dir) {
        return Err("The active footprint is not inside a .pretty library folder.".into());
    }
    if !is_pretty_dir(other_dir) {
        return Err(CompareKind::FootprintLibrary.wrong_ext_msg().into());
    }
    if is_same_dir(current_dir, other_dir) {
        return Err("Select a different .pretty folder to compare with.".into());
    }

    let cur_files = list_kicad_mods(current_dir)?;
    let other_files = list_kicad_mods(other_dir)?;
    let mut all_stems: BTreeSet<String> = cur_files.keys().cloned().collect();
    all_stems.extend(other_files.keys().cloned());
    if let Some((stem, _)) = live_override {
        all_stems.insert(stem.to_owned());
    }

    let load_cur = |stem: &str| -> Result<String, String> {
        if let Some((_, live_text)) = live_override.filter(|(s, _)| *s == stem) {
            extract_footprint_compact(live_text, &current_dir.join(format!("{stem}.kicad_mod")))
        } else {
            let cp = &cur_files[stem];
            let text = std::fs::read_to_string(cp)
                .map_err(|e| format!("Cannot read {}: {e}", cp.display()))?;
            extract_footprint_compact(&text, cp)
        }
    };
    let load_other = |op: &Path| -> Result<String, String> {
        let text = std::fs::read_to_string(op)
            .map_err(|e| format!("Cannot read {}: {e}", op.display()))?;
        extract_footprint_compact(&text, op)
    };

    let mut out = DocDiff::default();
    for stem in all_stems {
        let cur_has = cur_files.contains_key(&stem)
            || live_override.is_some_and(|(s, _)| s == stem);
        let other_path = other_files.get(&stem);
        match (cur_has, other_path) {
            (true, None) => {
                let _ = load_cur(&stem)?;
                out.added.push(format!("Footprint {stem}"));
            }
            (false, Some(op)) => {
                let _ = load_other(op)?;
                out.removed.push(format!("Footprint {stem}"));
            }
            (true, Some(op)) => {
                let cur_compact = load_cur(&stem)?;
                let other_compact = load_other(op)?;
                if cur_compact != other_compact {
                    out.modified.push(format!("Footprint {stem}"));
                }
            }
            (false, None) => {}
        }
    }
    Ok(out)
}

impl KicadBloodPane {
    pub(super) fn compare_with_file_prompt(
        &mut self,
        kind: CompareKind,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let open_path = match kind {
            CompareKind::Board => {
                if self.mode() != EditorMode::Pcb {
                    return Err("Compare Board with File is only available on boards.".into());
                }
                let sheet = self.board()?.0;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first.".into());
                }
                sheet.doc.path().to_owned()
            }
            CompareKind::Schematic => {
                if self.mode() != EditorMode::Schematic {
                    return Err(
                        "Compare Schematic with File is only available on schematics.".into(),
                    );
                }
                let sheet = self.sheet()?;
                if sheet.tools.busy() {
                    return Err("Finish or cancel the active tool first.".into());
                }
                sheet.doc.path().to_owned()
            }
            CompareKind::SymbolLibrary => {
                if self.mode() != EditorMode::Symbol {
                    return Err(
                        "Compare Symbol Library with File is only available in the Symbol Editor."
                            .into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Symbol)
                    .ok_or("No symbol library is open.")?;
                lib.read(cx).doc.path.clone()
            }
            CompareKind::FootprintLibrary => {
                if self.mode() != EditorMode::Footprint {
                    return Err(
                        "Compare Footprint Library with File is only available in the Footprint Editor."
                            .into(),
                    );
                }
                let lib = self
                    .libraries
                    .get(&EditorMode::Footprint)
                    .ok_or("No footprint is open.")?;
                let dir = lib
                    .read(cx)
                    .doc
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                if !is_pretty_dir(&dir) {
                    return Err(
                        "The active footprint is not inside a .pretty library folder.".into(),
                    );
                }
                dir
            }
        };

        let is_dir_pick = kind == CompareKind::FootprintLibrary;
        let options = PathPromptOptions {
            files: !is_dir_pick,
            directories: is_dir_pick,
            multiple: false,
            prompt: Some(kind.prompt().into()),
        };
        let answer = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let file = match answer.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => return,
            };
            let Some(other_path) = file else { return };
            let _ = this.update(cx, |this, cx| {
                let res = this.run_compare_with_file(kind, &open_path, other_path, cx);
                this.say(res);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn run_compare_with_file(
        &mut self,
        kind: CompareKind,
        expected_open: &Path,
        other_path: PathBuf,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let ext_ok = other_path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(kind.extension()));
        if !ext_ok {
            return Err(kind.wrong_ext_msg().into());
        }

        if kind == CompareKind::FootprintLibrary {
            let lib = self
                .libraries
                .get(&EditorMode::Footprint)
                .ok_or("No footprint is open.")?;
            let (cur_dir, live_stem, live_text) = {
                let r = lib.read(cx);
                let dir = r
                    .doc
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default();
                let stem = r
                    .doc
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned);
                (dir, stem, r.doc.text())
            };
            if cur_dir != expected_open {
                return Err("Active footprint library changed while choosing folder.".into());
            }
            let diff = compare_pretty_dirs(
                &cur_dir,
                &other_path,
                live_stem.as_deref().map(|s| (s, live_text.as_str())),
            )?;
            let pages = build_compare_pages(kind, &cur_dir, &other_path, &diff);
            self.resolution = Some(resolution::Report::static_report(kind.title(), pages));
            return Ok(());
        }

        // Snapshot live open document text briefly under `doc.turn()?`, then drop before disk I/O.
        let (open_path, live_text, target_other_path) = match kind {
            CompareKind::Board => {
                let sheet = self.board()?.0;
                if sheet.doc.path() != expected_open {
                    return Err("Active board changed while choosing file.".into());
                }
                if is_same_project_file(sheet.doc.path(), &other_path) {
                    return Err(
                        "Select a board file from another project to compare.".into(),
                    );
                }
                let _turn = sheet.doc.turn()?;
                (sheet.doc.path().to_owned(), sheet.doc.text()?, other_path)
            }
            CompareKind::Schematic => {
                let root_path = self.schematic_root_path();
                let (inst_path, _) = self.active_kicad_sheet_path();
                let sheet = self.sheet()?;
                if sheet.doc.path() != expected_open {
                    return Err("Active schematic changed while choosing file.".into());
                }
                let active_root = root_path.as_deref().unwrap_or_else(|| sheet.doc.path());
                if is_same_project_file(active_root, &other_path) {
                    return Err(
                        "Select a schematic file from another project to compare.".into(),
                    );
                }
                let (p, t) = {
                    let _turn = sheet.doc.turn()?;
                    (sheet.doc.path().to_owned(), sheet.doc.text()?)
                };
                let resolved = resolve_comparison_sheet_path(&other_path, &inst_path);
                (p, t, resolved)
            }
            CompareKind::SymbolLibrary => {
                let lib = self
                    .libraries
                    .get(&EditorMode::Symbol)
                    .ok_or("No symbol library is open.")?;
                let r = lib.read(cx);
                if r.doc.path != expected_open {
                    return Err("Active symbol library changed while choosing file.".into());
                }
                (r.doc.path.clone(), r.doc.text(), other_path)
            }
            CompareKind::FootprintLibrary => unreachable!(),
        };

        let other_text = std::fs::read_to_string(&target_other_path)
            .map_err(|e| format!("Cannot read {}: {e}", target_other_path.display()))?;
        let live_tree = sexpr::parse(&live_text)
            .map_err(|e| format!("Cannot parse {}: {e:?}", open_path.display()))?;
        let other_tree = sexpr::parse(&other_text)
            .map_err(|e| format!("Cannot parse {}: {e:?}", target_other_path.display()))?;
        if other_tree.key() != kind.root_key() {
            return Err(kind.wrong_ext_msg().into());
        }

        let diff = diff_sexpr_documents(kind, &live_tree, &other_tree);
        let pages = build_compare_pages(kind, &open_path, &target_other_path, &diff);
        self.resolution = Some(resolution::Report::static_report(kind.title(), pages));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn board_diff_detects_added_removed_modified_and_metadata() {
        let base = sexpr::parse(
            r#"(kicad_pcb (version 20241229)
                (footprint "R:R_0603" (uuid "00000000-0000-0000-0000-000000000001")
                    (property "Reference" "R1") (property "Value" "10k"))
                (segment (start 0 0) (end 10 0) (width 0.2) (layer "F.Cu") (uuid "00000000-0000-0000-0000-000000000002"))
            )"#,
        )
        .unwrap();
        assert!(diff_sexpr_documents(CompareKind::Board, &base, &base).is_empty());

        let live = sexpr::parse(
            r#"(kicad_pcb (version 20260826)
                (footprint "R:R_0603" (uuid "00000000-0000-0000-0000-000000000001")
                    (property "Reference" "R1") (property "Value" "22k"))
                (footprint "C:C_0603" (uuid "00000000-0000-0000-0000-000000000003")
                    (property "Reference" "C1") (property "Value" "100n"))
            )"#,
        )
        .unwrap();
        let diff = diff_sexpr_documents(CompareKind::Board, &live, &base);
        assert!(diff.metadata.iter().any(|m| m.contains("version")));
        assert!(diff.added.iter().any(|a| a.contains("Footprint C1 (100n)")));
        assert!(diff.removed.iter().any(|r| r == "segment"));
        assert!(diff.modified.iter().any(|m| m.contains("Footprint R1 (22k)")));
    }

    #[test]
    fn schematic_and_symbol_library_diffs_work() {
        let sch_other = sexpr::parse(
            r#"(kicad_sch (version 20250114)
                (symbol (lib_id "Device:R") (uuid "00000000-0000-0000-0000-000000000010")
                    (property "Reference" "R1") (property "Value" "1k"))
                (label "NET_A" (uuid "00000000-0000-0000-0000-000000000011"))
            )"#,
        )
        .unwrap();
        let sch_live = sexpr::parse(
            r#"(kicad_sch (version 20250114)
                (symbol (lib_id "Device:R") (uuid "00000000-0000-0000-0000-000000000010")
                    (property "Reference" "R1") (property "Value" "4.7k"))
                (label "NET_B" (uuid "00000000-0000-0000-0000-000000000012"))
            )"#,
        )
        .unwrap();
        let sdiff = diff_sexpr_documents(CompareKind::Schematic, &sch_live, &sch_other);
        assert!(sdiff.modified.iter().any(|m| m.contains("Symbol R1 (4.7k)")));
        assert!(sdiff.added.iter().any(|a| a.contains("NET_B")));
        assert!(sdiff.removed.iter().any(|r| r.contains("NET_A")));

        let lib_other = sexpr::parse(
            r#"(kicad_symbol_lib (version 20241209)
                (symbol "R" (property "Value" "R"))
                (symbol "OLD" (property "Value" "OLD"))
            )"#,
        )
        .unwrap();
        let lib_live = sexpr::parse(
            r#"(kicad_symbol_lib (version 20241209)
                (symbol "R" (property "Value" "Resistor"))
                (symbol "NEW" (property "Value" "NEW"))
            )"#,
        )
        .unwrap();
        let ldiff = diff_sexpr_documents(CompareKind::SymbolLibrary, &lib_live, &lib_other);
        assert_eq!(ldiff.added, vec!["Symbol NEW"]);
        assert_eq!(ldiff.removed, vec!["Symbol OLD"]);
        assert_eq!(ldiff.modified, vec!["Symbol R"]);

        // Schematic ellipse / ellipse_arc radius change is detected.
        let ell_a = sexpr::parse(
            r#"(kicad_sch (version 20250114)
                (ellipse (center 0 0) (major_radius 2) (minor_radius 1) (uuid "00000000-0000-0000-0000-000000000020"))
            )"#,
        )
        .unwrap();
        let ell_b = sexpr::parse(
            r#"(kicad_sch (version 20250114)
                (ellipse (center 0 0) (major_radius 3) (minor_radius 1) (uuid "00000000-0000-0000-0000-000000000020"))
            )"#,
        )
        .unwrap();
        let ediff = diff_sexpr_documents(CompareKind::Schematic, &ell_b, &ell_a);
        assert_eq!(ediff.modified, vec!["ellipse"]);
    }

    #[test]
    fn compare_pretty_dirs_detects_added_removed_modified_live_and_rejects_same_dir() {
        let base = std::env::temp_dir().join(format!("kb_cmp_pretty_{}", std::process::id()));
        let dir_a = base.join("LibA.pretty");
        let dir_b = base.join("LibB.pretty");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();

        let fp_same = r#"(footprint "Same" (layer "F.Cu") (pad 01 smd rect (at 0 0) (size 1 1)))"#;
        let fp_same_wrapped = r#"(kicad_footprint_lib (version 20261031) (footprint "Same" (layer "F.Cu") (pad "01" smd rect (at 0.0000 -0.0) (size 1.0000 1))))"#;
        let fp_pad_name_diff_a = r#"(footprint "PadName" (pad 01 smd rect (at 0 0) (size 1 1)))"#;
        let fp_pad_name_diff_b = r#"(footprint "PadName" (pad 1 smd rect (at 0 0) (size 1 1)))"#;
        let fp_text_same_a = r#"(footprint "TextSame" (descr 0508) (tags 0508) (fp_text user 01 (at 0 0)) (fp_text user locked 02 (at 1.0 0)))"#;
        let fp_text_same_b = r#"(footprint "TextSame" (descr "0508") (tags "0508") (fp_text user "01" (at 0.0 0)) (fp_text user locked "02" (at 1 0.0)))"#;
        let fp_text_diff_a = r#"(footprint "TextDiff" (fp_text user 01 (at 0 0)))"#;
        let fp_text_diff_b = r#"(footprint "TextDiff" (fp_text user 1 (at 0 0)))"#;
        let fp_text_locked_diff_a = r#"(footprint "TextLockedDiff" (fp_text user locked 01 (at 0 0)))"#;
        let fp_text_locked_diff_b = r#"(footprint "TextLockedDiff" (fp_text user locked 1 (at 0 0)))"#;
        let fp_tags_diff_a = r#"(footprint "TagsDiff" (tags 0508))"#;
        let fp_tags_diff_b = r#"(footprint "TagsDiff" (tags 508))"#;
        let fp_descr_diff_a = r#"(footprint "DescrDiff" (descr 0508))"#;
        let fp_descr_diff_b = r#"(footprint "DescrDiff" (descr 508))"#;
        let fp_mod_disk = r#"(footprint "Mod" (layer "F.Cu"))"#;
        let fp_mod_live = r#"(footprint "Mod" (layer "B.Cu"))"#;
        let fp_only_a = r#"(footprint "OnlyA" (layer "F.Cu"))"#;
        let fp_only_b = r#"(footprint "OnlyB" (layer "F.Cu"))"#;

        std::fs::write(dir_a.join("Same.kicad_mod"), fp_same).unwrap();
        std::fs::write(dir_b.join("Same.KICAD_MOD"), fp_same_wrapped).unwrap();
        std::fs::write(dir_a.join("PadName.kicad_mod"), fp_pad_name_diff_a).unwrap();
        std::fs::write(dir_b.join("PadName.kicad_mod"), fp_pad_name_diff_b).unwrap();
        std::fs::write(dir_a.join("TextSame.kicad_mod"), fp_text_same_a).unwrap();
        std::fs::write(dir_b.join("TextSame.kicad_mod"), fp_text_same_b).unwrap();
        std::fs::write(dir_a.join("TextDiff.kicad_mod"), fp_text_diff_a).unwrap();
        std::fs::write(dir_b.join("TextDiff.kicad_mod"), fp_text_diff_b).unwrap();
        std::fs::write(dir_a.join("TextLockedDiff.kicad_mod"), fp_text_locked_diff_a).unwrap();
        std::fs::write(dir_b.join("TextLockedDiff.kicad_mod"), fp_text_locked_diff_b).unwrap();
        std::fs::write(dir_a.join("TagsDiff.kicad_mod"), fp_tags_diff_a).unwrap();
        std::fs::write(dir_b.join("TagsDiff.kicad_mod"), fp_tags_diff_b).unwrap();
        std::fs::write(dir_a.join("DescrDiff.kicad_mod"), fp_descr_diff_a).unwrap();
        std::fs::write(dir_b.join("DescrDiff.kicad_mod"), fp_descr_diff_b).unwrap();
        std::fs::write(dir_a.join("Mod.kicad_mod"), fp_mod_disk).unwrap();
        std::fs::write(dir_b.join("Mod.kicad_mod"), fp_mod_disk).unwrap();
        std::fs::write(dir_a.join("OnlyA.kicad_mod"), fp_only_a).unwrap();
        std::fs::write(dir_b.join("OnlyB.kicad_mod"), fp_only_b).unwrap();

        // Comparing against the same directory is refused.
        assert!(compare_pretty_dirs(&dir_a, &dir_a, None).is_err());

        // Malformed live-only or disk-only footprint fails instead of reporting Added/Removed.
        assert!(compare_pretty_dirs(&dir_a, &dir_b, Some(("Bad", "(footprint"))).is_err());

        // Numeric normalization makes (size 1 1) == (size 1.0000 1), while quoted/bare text
        // slots ("01" vs "1" on pad and fp_text with optional legacy `locked`) stay distinct.
        let diff = compare_pretty_dirs(&dir_a, &dir_b, Some(("Mod", fp_mod_live))).unwrap();
        assert_eq!(diff.added, vec!["Footprint OnlyA"]);
        assert_eq!(diff.removed, vec!["Footprint OnlyB"]);
        assert_eq!(
            diff.modified,
            vec![
                "Footprint DescrDiff",
                "Footprint Mod",
                "Footprint PadName",
                "Footprint TagsDiff",
                "Footprint TextDiff",
                "Footprint TextLockedDiff",
            ]
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn resolves_hierarchical_child_sheet_by_kiid_path_and_rejects_same_project() {
        let tmp = std::env::temp_dir().join(format!(
            "bp-compare-file-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let proj_a = tmp.join("proj_a");
        let proj_b = tmp.join("proj_b");
        std::fs::create_dir_all(&proj_a).unwrap();
        std::fs::create_dir_all(&proj_b).unwrap();

        let root_a = proj_a.join("top.kicad_sch");
        let root_b = proj_b.join("top.kicad_sch");
        let child_b = proj_b.join("child.kicad_sch");
        std::fs::write(&root_a, r#"(kicad_sch (uuid "00000000-0000-0000-0000-000000000001"))"#)
            .unwrap();
        std::fs::write(
            &root_b,
            r#"(kicad_sch (uuid "00000000-0000-0000-0000-000000000001")
                (sheet (uuid "00000000-0000-0000-0000-0000000000aa")
                    (property "Sheetfile" "child.kicad_sch"))
            )"#,
        )
        .unwrap();
        std::fs::write(
            &child_b,
            r#"(kicad_sch (uuid "00000000-0000-0000-0000-0000000000bb")
                (wire (pts (xy 0 0) (xy 5 0)) (uuid "00000000-0000-0000-0000-0000000000cc"))
            )"#,
        )
        .unwrap();

        // Same project rejected; different project allowed.
        assert!(is_same_project_file(&root_a, &proj_a.join("top.kicad_pcb")));
        assert!(!is_same_project_file(&root_a, &root_b));

        // Matching child KIID path resolves to child_b; absent path falls back to root_b.
        assert_eq!(
            resolve_comparison_sheet_path(
                &root_b,
                "/00000000-0000-0000-0000-000000000001/00000000-0000-0000-0000-0000000000aa"
            ),
            child_b
        );
        assert_eq!(
            resolve_comparison_sheet_path(
                &root_b,
                "/00000000-0000-0000-0000-000000000001/00000000-0000-0000-0000-0000000000ff"
            ),
            root_b
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
