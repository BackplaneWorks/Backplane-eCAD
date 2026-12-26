//! KiCad's Create Bus Alias (`eeschema.InteractiveEdit.createBusAlias`):
//! collects unique labeled non-bus nets from selected schematic items, prompts
//! for an alias name (and optional immediate `{Alias}` bus label placement),
//! preserves legacy sheet `(bus_alias ...)` definitions when the project's
//! `schematic.bus_aliases` map has not yet taken over, and writes the updated
//! map into the root project's `.kicad_pro`.
use super::*;
use crate::editors::board_setup::{change_project, project_of};
use crate::editors::schematic_hierarchy::top_sheet_file;
use crate::editors::sexpr::{self, Sexpr};
use crate::editors::tools::LabelKind;
use crate::engine::{is_piece, project_aliases};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

const ALIAS_NAME: &str = "Alias name";
const PLACE_LABEL: &str = "Place a bus label";

/// KiCad `UnescapeString` (`common/string_utils.cpp:399-475`).
pub(super) fn unescape_string(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    if chars.len() <= 2 {
        return source.to_owned();
    }
    let mut out = String::with_capacity(source.len());
    let mut prev = '\0';
    let mut ch = '\0';
    let mut i = 0;
    while i < chars.len() {
        prev = ch;
        ch = chars[i];
        if ch == '{' {
            let mut token = String::new();
            let mut depth = 1usize;
            let mut terminated = false;
            i += 1;
            while i < chars.len() {
                ch = chars[i];
                if ch == '{' {
                    depth += 1;
                } else if ch == '}' {
                    depth -= 1;
                }
                if depth == 0 {
                    terminated = true;
                    break;
                }
                token.push(ch);
                i += 1;
            }
            if !terminated {
                out.push('{');
                out.push_str(&unescape_string(&token));
            } else if matches!(prev, '$' | '~' | '^' | '_') {
                out.push('{');
                out.push_str(&unescape_string(&token));
                out.push('}');
            } else {
                match token.as_str() {
                    "dblquote" => out.push('"'),
                    "quote" => out.push('\''),
                    "lt" => out.push('<'),
                    "gt" => out.push('>'),
                    "backslash" => out.push('\\'),
                    "slash" => out.push('/'),
                    "bar" => out.push('|'),
                    "comma" => out.push(','),
                    "colon" => out.push(':'),
                    "space" => out.push(' '),
                    "dollar" => out.push('$'),
                    "tab" => out.push('\t'),
                    "return" => out.push('\n'),
                    "brace" => out.push('{'),
                    _ => {
                        out.push('{');
                        out.push_str(&unescape_string(&token));
                        out.push('}');
                    }
                }
            }
        } else {
            out.push(ch);
        }
        i += 1;
    }
    out
}

/// KiCad `EscapeString(name, CTX_NETNAME)` (`common/string_utils.cpp:273-282`)
/// followed by space escaping (`sch_editor_control.cpp:1661-1666`), wrapped in `{...}`.
pub(super) fn escape_bus_alias_label(name: &str) -> String {
    let mut escaped = String::with_capacity(name.len() + 2);
    escaped.push('{');
    for c in name.chars() {
        match c {
            '/' => escaped.push_str("{slash}"),
            '\n' | '\r' => {}
            ' ' => escaped.push_str("\\ "),
            _ => escaped.push(c),
        }
    }
    escaped.push('}');
    escaped
}

fn is_escape_token(token: &str) -> bool {
    matches!(
        token,
        "dblquote"
            | "quote"
            | "lt"
            | "gt"
            | "backslash"
            | "slash"
            | "bar"
            | "comma"
            | "colon"
            | "space"
            | "dollar"
            | "tab"
            | "return"
            | "brace"
    )
}

/// True when `text` uses KiCad bus vector (`D[0..7]`) or bus group (`{I2C}`, `USB{DP DM}`) syntax.
/// Formatting/escape braces (`~{RST}`, `${VAR}`, `^{sup}`, `_{sub}`, `{slash}`) are NOT buses.
pub(super) fn is_bus_syntax(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut prev = '\0';
    while i < chars.len() {
        let ch = chars[i];
        if ch == '[' {
            let mut j = i + 1;
            let mut inside = String::new();
            while j < chars.len() && chars[j] != ']' {
                inside.push(chars[j]);
                j += 1;
            }
            if j < chars.len() && inside.contains("..") {
                return true;
            }
        } else if ch == '{' {
            let mut j = i + 1;
            let mut depth = 1usize;
            let mut inside = String::new();
            while j < chars.len() {
                if chars[j] == '{' {
                    depth += 1;
                } else if chars[j] == '}' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                inside.push(chars[j]);
                j += 1;
            }
            if depth == 0 && !matches!(prev, '$' | '~' | '^' | '_') && !is_escape_token(&inside) {
                return true;
            }
            if depth == 0 {
                prev = '}';
                i = j + 1;
                continue;
            }
        }
        prev = ch;
        i += 1;
    }
    false
}

/// Schematic item kinds that participate in electrical connectivity (`SCH_CONNECTION`).
/// Non-connectable items (`text`, `text_box`, `polyline`, `symbol`, `sheet`, etc.) are skipped,
/// matching `sch_editor_control.cpp:1619-1639`.
fn is_connectable_key(key: &str) -> bool {
    matches!(
        key,
        "wire"
            | "bus"
            | "bus_entry"
            | "junction"
            | "label"
            | "global_label"
            | "hierarchical_label"
            | "pin"
    )
}

fn is_auto_net_name(local: &str) -> bool {
    local.is_empty() || local.starts_with("Net-(") || local.starts_with("unconnected-(")
}

/// Per-item snapshot extracted from the active schematic selection for pure member collection.
#[derive(Clone, Debug)]
pub(super) struct SelectedConnection {
    /// S-expr item key (`"wire"`, `"bus"`, `"label"`, `"text"`, `"pin"`, ...).
    pub key: String,
    /// Own label text when the item is a label/sheet-pin, if any.
    pub label_text: Option<String>,
    /// Net name reported by `Document::class_net`, if any.
    pub class_net: Option<String>,
}

/// Collect unique labeled non-bus member net names in selection order
/// (`sch_editor_control.cpp:1592-1645`).
pub(super) fn collect_bus_alias_members(items: &[SelectedConnection]) -> Result<Vec<String>, String> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut members: Vec<String> = Vec::new();

    for item in items {
        if !is_connectable_key(&item.key) {
            continue;
        }
        if item.key == "bus" {
            return Err("Select individual labeled nets, not a bus.".into());
        }
        if let Some(lbl) = item.label_text.as_deref()
            && is_bus_syntax(lbl)
        {
            return Err("Select individual labeled nets, not a bus.".into());
        }

        let raw_local = match item.class_net.as_deref() {
            Some(net) => {
                // `sheet_nets::class_net` turns buses into wildcard patterns (`of_bus`), e.g. `/D*` or `/a/USB.*`.
                let local = net.rsplit('/').next().unwrap_or(net);
                let label_has_star = item.label_text.as_deref().is_some_and(|l| l.contains('*'));
                if is_bus_syntax(local) || (local.ends_with('*') && !label_has_star) {
                    return Err("Select individual labeled nets, not a bus.".into());
                }
                if is_auto_net_name(local) {
                    return Err("All selected nets must be labeled.".into());
                }
                local
            }
            None => {
                // Standalone labels still carry their own driver name; unconnected wires/junctions/pins do not.
                if matches!(item.key.as_str(), "label" | "global_label" | "hierarchical_label") {
                    let Some(lbl) = item.label_text.as_deref() else {
                        return Err("All selected nets must be labeled.".into());
                    };
                    if is_auto_net_name(lbl) {
                        return Err("All selected nets must be labeled.".into());
                    }
                    lbl
                } else {
                    return Err("All selected nets must be labeled.".into());
                }
            }
        };

        let clean = unescape_string(raw_local).trim().to_owned();
        if clean.is_empty() {
            return Err("All selected nets must be labeled.".into());
        }
        if seen.insert(clean.clone()) {
            members.push(clean);
        }
    }

    if members.len() < 2 {
        return Err("Select at least two labeled nets.".into());
    }
    Ok(members)
}

/// Extract `(bus_alias "NAME" (members ...))` definitions from a parsed schematic S-expr.
fn aliases_in_tree(tree: &Sexpr) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for alias in tree.all("bus_alias") {
        let name = alias.arg(0).trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let members = alias
            .get("members")
            .map(|m| {
                m.items()
                    .iter()
                    .skip(1)
                    .map(|n| n.text().trim().to_owned())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        out.push((name, members));
    }
    out
}

/// Map label and sheet-pin UUIDs to their text from a parsed schematic tree.
fn label_texts_by_uuid(tree: &Sexpr) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for key in ["label", "global_label", "hierarchical_label"] {
        for node in tree.all(key) {
            if let Some(u) = node.get("uuid") {
                map.insert(u.arg(0), node.arg(0));
            }
        }
    }
    for sheet in tree.all("sheet") {
        for pin in sheet.all("pin") {
            if let Some(u) = pin.get("uuid") {
                map.insert(u.arg(0), pin.arg(0));
            }
        }
    }
    map
}

/// Walk the project's schematic hierarchy (root + `schematic.top_level_sheets` + child sheets),
/// preferring live text from `open_sheets` and falling back to `read_sheet`, returning legacy
/// `(bus_alias ...)` definitions in first-seen order (mirroring `engine/sheet_nets.rs:borrow_aliases`).
/// Missing files and S-expr parse errors are propagated instead of silently treating a branch as empty.
pub(super) fn collect_legacy_project_aliases(
    root: &Path,
    project: &Value,
    open_sheets: &HashMap<PathBuf, String>,
    mut read_sheet: impl FnMut(&Path) -> Result<String, String>,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_owned());
    let folder = root.parent().unwrap_or(Path::new(""));
    let tops = project["schematic"]["top_level_sheets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(top_sheet_file);
    let mut next: Vec<PathBuf> = std::iter::once(root.to_owned())
        .chain(tops.map(|f| folder.join(f)))
        .collect();
    next.reverse();

    let mut seen_files: HashSet<PathBuf> = HashSet::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut aliases: Vec<(String, Vec<String>)> = Vec::new();

    while let Some(at) = next.pop() {
        let canon = real(&at);
        if !seen_files.insert(canon.clone()) {
            continue;
        }
        let text = match open_sheets.get(&canon).or_else(|| open_sheets.get(&at)) {
            Some(live) => live.clone(),
            None => read_sheet(&at)?,
        };
        let tree = sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", at.display()))?;
        for (name, members) in aliases_in_tree(&tree) {
            if seen_names.insert(name.clone()) {
                aliases.push((name, members));
            }
        }
        let from = at.parent().unwrap_or(Path::new(""));
        let children: Vec<String> = tree.all("sheet").filter_map(Sexpr::sheet_file).collect();
        next.extend(children.iter().rev().map(|f| from.join(f)));
    }
    Ok(aliases)
}

/// Resolve the active bus aliases for duplicate checking and migration:
/// - When `project_aliases(project)` returns `Some(listed)` (non-empty map, or explicit `{}` at
///   `meta.version >= 4`), the project map is authoritative and `load_legacy` is NOT called.
/// - When `project_aliases(project)` returns `None` (absent, `null`, or `{}` at `meta.version` 1..4),
///   `load_legacy` is invoked to load live legacy sheet aliases so they are checked for duplicates
///   and preserved when writing the first project map.
pub(super) fn resolve_active_bus_aliases(
    project: &Value,
    load_legacy: impl FnOnce() -> Result<Vec<(String, Vec<String>)>, String>,
) -> Result<Vec<(String, Vec<String>)>, String> {
    match project_aliases(project) {
        Some(listed) => Ok(listed),
        None => load_legacy(),
    }
}

/// Validate `name` and merge `name -> members` into `project["schematic"]["bus_aliases"]`,
/// rejecting empty or duplicate names and preserving legacy sheet aliases when transitioning
/// from sheet-defined aliases to project-defined aliases.
/// `load_legacy` is only called when `project_aliases(project)` is `None`.
pub(super) fn merge_bus_alias(
    project: &mut Value,
    name: &str,
    members: &[String],
    load_legacy: impl FnOnce() -> Result<Vec<(String, Vec<String>)>, String>,
) -> Result<String, String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Alias name cannot be empty.".into());
    }
    let active = resolve_active_bus_aliases(project, load_legacy)?;
    if active.iter().any(|(existing, _)| existing == trimmed) {
        return Err(format!("Alias name '{trimmed}' already in use."));
    }

    if !project["schematic"].is_object() {
        project["schematic"] = json!({});
    }
    let mut map = Map::new();
    for (k, v) in active {
        map.insert(k, json!(v));
    }
    map.insert(trimmed.to_owned(), json!(members));
    project["schematic"]["bus_aliases"] = Value::Object(map);
    Ok(trimmed.to_owned())
}

/// State held by `Form` while the Create Bus Alias modal is open.
#[derive(Clone, Debug, Default)]
pub(super) struct BusAliasForm {
    pub root: PathBuf,
    pub members: Vec<String>,
    pub existing: Vec<(String, Vec<String>)>,
}

impl Form {
    pub(super) fn lay_out_bus_alias(&mut self, data: BusAliasForm) {
        let preview = data.members.join(", ");
        self.head(&format!("Members ({}): {preview}", data.members.len()));
        self.text(ALIAS_NAME, String::new());
        // KiCad `DIALOG_CREATE_BUS_ALIAS_BASE` defaults "Place a bus label" ON.
        self.tick(PLACE_LABEL, true);
        self.bus_alias = data;
        self.active = 1;
    }

    pub(super) fn bus_alias_said(&self) -> Result<String, String> {
        let name = self.typed(ALIAS_NAME)?.trim();
        if name.is_empty() {
            return Err("Alias name cannot be empty.".into());
        }
        if self.bus_alias.existing.iter().any(|(k, _)| k == name) {
            return Err(format!("Alias name '{name}' already in use."));
        }
        let place = if self.is(PLACE_LABEL) {
            format!(" and place {}", escape_bus_alias_label(name))
        } else {
            String::new()
        };
        Ok(format!(
            "Create bus alias '{}' ({} nets){place}",
            name,
            self.bus_alias.members.len()
        ))
    }
}

impl KicadBloodPane {
    /// Gather live legacy sheet `(bus_alias ...)` definitions across the open/parked/agent
    /// schematic hierarchy. Only invoked when `project_aliases(project)` is `None`.
    fn live_legacy_aliases(
        &mut self,
        root: &Path,
        project: &Value,
    ) -> Result<Vec<(String, Vec<String>)>, String> {
        let mut open_sheets: HashMap<PathBuf, String> = HashMap::new();
        if self.hierarchy.tree.is_some() {
            // Refresh the live hierarchy tree first so a newly added child link on the root is
            // visible to `sheets_now()` / `take_in_sheets()` before reading legacy aliases.
            self.reread_tree()?;
            let _ = self.sheets_now()?;
        }
        for sheet in self.open_schematics() {
            let text = sheet.doc.text()?;
            let path = sheet.doc.path().to_owned();
            let canon = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            open_sheets.insert(canon, text.clone());
            open_sheets.insert(path, text);
        }
        let apart = crate::engine::unsaved_apart()?;
        collect_legacy_project_aliases(root, project, &open_sheets, |p| {
            if apart.iter().any(|a| is_file(a, p)) {
                return Err(format!(
                    "Sheet '{}' has unsaved external edits; open or save it first.",
                    p.display()
                ));
            }
            crate::engine::text_of(p)
        })
    }

    pub(in crate::editors::pane) fn open_bus_alias(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Create Bus Alias is only available in schematics.".into());
        }
        let root = self
            .hierarchy
            .tree
            .as_ref()
            .map(|t| t.root_file.clone())
            .unwrap_or_else(|| {
                self.sheets
                    .get(&EditorMode::Schematic)
                    .map(|s| s.doc.path().to_owned())
                    .unwrap_or_default()
            });

        let sheet = self.sheet()?;
        // Use `tools.ordered()` to preserve selection order (`Z` then `A`) rather than `BTreeSet` ID order.
        let ids: Vec<u64> = sheet.tools.ordered().to_vec();
        let tree = sexpr::parse(&sheet.doc.text()?)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let labels_by_uuid = label_texts_by_uuid(&tree);

        let mut selected = Vec::with_capacity(ids.len());
        for id in ids {
            // Use `doc.filed(id)` for ALL IDs (including piece IDs) so schematic symbol fields
            // (`property`) are skipped rather than misclassified as `"pin"`.
            let Ok(filed) = sheet.doc.filed(id) else {
                continue;
            };
            let label_text = if !is_piece(id)
                && matches!(
                    filed.key.as_str(),
                    "label" | "global_label" | "hierarchical_label" | "pin"
                )
            {
                sheet.doc.uuid(id).ok().and_then(|u| labels_by_uuid.get(&u).cloned())
            } else {
                None
            };
            let class_net = if is_connectable_key(&filed.key) {
                sheet.doc.class_net(id)?
            } else {
                None
            };
            selected.push(SelectedConnection {
                key: filed.key,
                label_text,
                class_net,
            });
        }

        let members = collect_bus_alias_members(&selected)?;
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();

        let project = project_of(&root)?;
        let existing = resolve_active_bus_aliases(&project, || {
            self.live_legacy_aliases(&root, &project)
        })?;

        let mut form = Form::new(Kind::BusAlias, doc_path, revision);
        form.lay_out_bus_alias(BusAliasForm { root, members, existing });
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_bus_alias(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let name = form.typed(ALIAS_NAME)?.trim().to_owned();
        let place_label = form.is(PLACE_LABEL);
        let data = form.bus_alias.clone();
        let path = form.path.clone();
        if self.sheet()?.doc.path() != path {
            return Err("Another sheet is open now. Close this and open it again.".into());
        }

        // Hold `person_turn` across refreshing live legacy aliases (including parked/agent-modified
        // sheets) and writing `.kicad_pro`, so an agent edit cannot slip in before the first
        // project map hides sheet aliases.
        let _turn = crate::engine::person_turn();
        let mut saved_name = String::new();
        change_project(&data.root, |project| {
            let snapshot = project.clone();
            saved_name = merge_bus_alias(project, &name, &data.members, || {
                self.live_legacy_aliases(&data.root, &snapshot)
            })?;
            Ok(())
        })?;

        if place_label {
            let label = escape_bus_alias_label(&saved_name);
            if let Ok(sheet) = self.sheet() {
                sheet.tools.set_mode(Mode::Label {
                    text: label.clone(),
                    kind: LabelKind::Local,
                });
            }
            self.message = Some(format!(
                "Bus alias '{saved_name}' created ({} nets); click to place {label}",
                data.members.len()
            ));
        } else {
            self.message = Some(format!(
                "Bus alias '{saved_name}' created ({} nets)",
                data.members.len()
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn conn(key: &str, label_text: Option<&str>, class_net: Option<&str>) -> SelectedConnection {
        SelectedConnection {
            key: key.to_owned(),
            label_text: label_text.map(str::to_owned),
            class_net: class_net.map(str::to_owned),
        }
    }

    fn read_file(p: &Path) -> Result<String, String> {
        fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()))
    }

    #[test]
    fn collects_selection_order_skips_non_connected_and_unescapes() {
        let items = vec![
            conn("wire", None, Some("/Sub/Z")),
            conn("text", None, None),
            conn("property", None, None),
            conn("wire", None, Some("/Sub/A{slash}1")),
            conn("wire", None, Some("/Sub/Z")),
        ];
        assert_eq!(collect_bus_alias_members(&items).unwrap(), vec!["Z", "A/1"]);
    }

    #[test]
    fn refuses_unlabeled_bus_and_too_few_nets() {
        assert_eq!(
            collect_bus_alias_members(&[
                conn("wire", None, Some("/Z")),
                conn("wire", None, Some("/Net-(R1-Pad1)")),
            ])
            .unwrap_err(),
            "All selected nets must be labeled."
        );
        assert_eq!(
            collect_bus_alias_members(&[
                conn("wire", None, Some("/Z")),
                conn("wire", None, None),
            ])
            .unwrap_err(),
            "All selected nets must be labeled."
        );
        assert_eq!(
            collect_bus_alias_members(&[
                conn("wire", None, Some("/Z")),
                conn("bus", None, Some("/D*")),
            ])
            .unwrap_err(),
            "Select individual labeled nets, not a bus."
        );
        assert_eq!(
            collect_bus_alias_members(&[
                conn("label", Some("D[0..7]"), Some("/D*")),
                conn("wire", None, Some("/Z")),
            ])
            .unwrap_err(),
            "Select individual labeled nets, not a bus."
        );
        assert_eq!(
            collect_bus_alias_members(&[
                conn("label", Some("{SPI}"), Some("/SPI.*")),
                conn("wire", None, Some("/Z")),
            ])
            .unwrap_err(),
            "Select individual labeled nets, not a bus."
        );
        assert_eq!(
            collect_bus_alias_members(&[conn("wire", None, Some("/Z"))]).unwrap_err(),
            "Select at least two labeled nets."
        );
        // Overbar `~{RESET}` is a regular net, NOT a bus!
        assert_eq!(
            collect_bus_alias_members(&[
                conn("label", Some("~{RESET}"), Some("/~{RESET}")),
                conn("wire", None, Some("/CLK")),
            ])
            .unwrap(),
            vec!["~{RESET}", "CLK"]
        );
    }

    #[test]
    fn escapes_bus_label_name_as_kicad_does() {
        assert_eq!(escape_bus_alias_label("Data Bus"), "{Data\\ Bus}");
        assert_eq!(escape_bus_alias_label("A/B C"), "{A{slash}B\\ C}");
        assert_eq!(escape_bus_alias_label("I2C"), "{I2C}");
    }

    #[test]
    fn legacy_child_alias_rejected_and_preserved_under_v3_or_null_but_hidden_at_v4_empty() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("top.kicad_sch");
        let child = dir.path().join("child.kicad_sch");
        fs::write(
            &root,
            r#"(kicad_sch (sheet (at 0 0) (size 10 10) (property "Sheetfile" "child.kicad_sch")))"#,
        )
        .unwrap();
        fs::write(
            &child,
            r#"(kicad_sch (bus_alias "OLD" (members "M1" "M2")))"#,
        )
        .unwrap();

        let members = vec!["Z".to_owned(), "A".to_owned()];

        // 1. Absent bus_aliases, 2. null bus_aliases, 3. {} at meta.version 3:
        for mut proj in [
            json!({ "meta": { "version": 3 }, "schematic": {} }),
            json!({ "meta": { "version": 3 }, "schematic": { "bus_aliases": null } }),
            json!({ "meta": { "version": 3 }, "schematic": { "bus_aliases": {} } }),
        ] {
            let snap = proj.clone();
            // Duplicate OLD must be rejected.
            assert_eq!(
                merge_bus_alias(&mut proj, "OLD", &members, || {
                    collect_legacy_project_aliases(&root, &snap, &HashMap::new(), read_file)
                })
                .unwrap_err(),
                "Alias name 'OLD' already in use."
            );
            // Saving NEW must preserve OLD alongside NEW.
            assert_eq!(
                merge_bus_alias(&mut proj, " NEW ", &members, || {
                    collect_legacy_project_aliases(&root, &snap, &HashMap::new(), read_file)
                })
                .unwrap(),
                "NEW"
            );
            assert_eq!(
                proj["schematic"]["bus_aliases"],
                json!({
                    "OLD": ["M1", "M2"],
                    "NEW": ["Z", "A"]
                })
            );
        }

        // 4. Explicit {} at meta.version 4 intentionally hides legacy OLD AND skips legacy reads:
        let mut v4 = json!({ "meta": { "version": 4 }, "schematic": { "bus_aliases": {} } });
        let mut legacy_read_called = false;
        assert_eq!(
            merge_bus_alias(&mut v4, "NEW", &members, || {
                legacy_read_called = true;
                Err("should not read legacy sheets at v4 {}".into())
            })
            .unwrap(),
            "NEW"
        );
        assert!(!legacy_read_called);
        assert_eq!(
            v4["schematic"]["bus_aliases"],
            json!({ "NEW": ["Z", "A"] })
        );
        assert_eq!(
            merge_bus_alias(&mut v4, "OLD", &members, || {
                legacy_read_called = true;
                Err("should not read legacy sheets at v4 {}".into())
            })
            .unwrap(),
            "OLD"
        );
        assert!(!legacy_read_called);
        assert_eq!(
            v4["schematic"]["bus_aliases"],
            json!({ "NEW": ["Z", "A"], "OLD": ["Z", "A"] })
        );
    }

    #[test]
    fn missing_or_corrupt_child_sheet_errors_under_legacy_mode_and_open_sheet_overrides_disk() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("top.kicad_sch");
        let child = dir.path().join("child.kicad_sch");
        fs::write(
            &root,
            r#"(kicad_sch (sheet (at 0 0) (size 10 10) (property "Sheetfile" "child.kicad_sch")))"#,
        )
        .unwrap();

        let v3 = json!({ "meta": { "version": 3 }, "schematic": {} });
        // Missing child sheet must propagate error rather than silently returning empty.
        assert!(collect_legacy_project_aliases(&root, &v3, &HashMap::new(), read_file).is_err());

        // Corrupt child sheet must propagate parse error.
        fs::write(&child, "(kicad_sch (bus_alias \"BROKEN\"").unwrap();
        assert!(collect_legacy_project_aliases(&root, &v3, &HashMap::new(), read_file).is_err());

        // Live parked/open child sheet text overrides disk (e.g. agent added OLD before Apply).
        let mut open = HashMap::new();
        open.insert(
            child.clone(),
            r#"(kicad_sch (bus_alias "OLD" (members "P1" "P2")))"#.to_owned(),
        );
        let found = collect_legacy_project_aliases(&root, &v3, &open, read_file).unwrap();
        assert_eq!(found, vec![("OLD".to_owned(), vec!["P1".to_owned(), "P2".to_owned()])]);
    }

    #[test]
    fn empty_alias_name_is_rejected() {
        let mut proj = json!({ "meta": { "version": 4 }, "schematic": { "bus_aliases": {} } });
        assert_eq!(
            merge_bus_alias(&mut proj, "   ", &["A".into(), "B".into()], || Ok(vec![])).unwrap_err(),
            "Alias name cannot be empty."
        );
    }
}
