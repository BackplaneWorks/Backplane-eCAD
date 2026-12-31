//! Highlight Net Chain (`pcbnew.EditorControl.highlightNetChain`,
//! `board_inspection_tool.cpp:2971-3075`; `eeschema.EditorControl.highlightNetChain`,
//! `sch_editor_control.cpp:1319-1360`):
//! highlights every net belonging to the net chain of the item under the cursor.
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum NetChainAction {
    Clear,
    Highlight { name: String, nets: Vec<String> },
    NoneFound,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SchNetChainAction {
    Clear,
    HighlightChain { name: String, nets: Vec<String> },
    HighlightNet(String),
}

fn parse_board_nets(board: &Sexpr) -> HashMap<i32, String> {
    let mut out = HashMap::new();
    for net in board.all("net") {
        let code = net.arg(0);
        let name = net.arg(1);
        if let Ok(c) = code.parse::<i32>()
            && !name.is_empty()
        {
            out.insert(c, name);
        }
    }
    out
}

fn resolve_member_net(net_node: &Sexpr, net_names: &HashMap<i32, String>) -> Option<String> {
    let raw = net_node.arg(0);
    if raw.is_empty() {
        return None;
    }
    let quoted = matches!(
        net_node.items().get(1),
        Some(Sexpr::Atom(tok)) if tok.starts_with('"')
    );
    if !quoted
        && let Ok(code) = raw.parse::<i32>()
        && let Some(mapped) = net_names.get(&code)
    {
        return Some(mapped.clone());
    }
    Some(raw)
}

/// Parse `(net_chains (net_chain (name "...") (members ...)))` from a `.kicad_pcb` root.
pub(super) fn parse_net_chains(board: &Sexpr) -> Vec<(String, Vec<String>)> {
    let net_names = parse_board_nets(board);
    let mut out = Vec::new();
    for block in board.all("net_chains") {
        for chain in block.all("net_chain") {
            let Some(name) = chain.get("name").map(|n| n.arg(0)).filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(members) = chain.get("members") else {
                continue;
            };
            let mut seen = HashSet::new();
            let mut nets = Vec::new();
            for item in members.items().iter().skip(1) {
                let resolved = match item.key() {
                    "net" => resolve_member_net(item, &net_names),
                    "member" => item
                        .get("net")
                        .and_then(|n| resolve_member_net(n, &net_names)),
                    _ => None,
                };
                if let Some(n) = resolved
                    && seen.insert(n.clone())
                {
                    nets.push(n);
                }
            }
            if !nets.is_empty() {
                out.push((name, nets));
            }
        }
    }
    out
}

/// Parse top-level `(net_chain "name" ... (nets "n1" "n2" ...))` from a root `.kicad_sch`
/// (`sch_io_kicad_sexpr_parser.cpp:6236-6285`).
pub(super) fn parse_schematic_net_chains(root: &Sexpr) -> Vec<(String, Vec<String>)> {
    let mut out = Vec::new();
    for chain in root.all("net_chain") {
        let name = chain.arg(0);
        if name.is_empty() {
            continue;
        }
        let mut seen = HashSet::new();
        let mut nets = Vec::new();
        for nets_node in chain.all("nets") {
            for item in nets_node.items().iter().skip(1) {
                let n = item.text();
                if !n.is_empty() && seen.insert(n.clone()) {
                    nets.push(n);
                }
            }
        }
        if !nets.is_empty() {
            out.push((name, nets));
        }
    }
    out
}

/// Decide the schematic highlight action (`sch_editor_control.cpp:1319-1360`):
/// highlights the chain if `cursor_net` belongs to one, highlights `cursor_net` alone if
/// unchained, or clears highlighting when the cursor is not over a net.
pub(super) fn decide_sch_net_chain_highlight(
    chains: &[(String, Vec<String>)],
    cursor_net: Option<&str>,
) -> SchNetChainAction {
    let Some(net) = cursor_net.filter(|s| !s.is_empty()) else {
        return SchNetChainAction::Clear;
    };
    if let Some((name, members)) = find_chain_for(chains, &[net.to_owned()]) {
        return SchNetChainAction::HighlightChain {
            name: name.to_owned(),
            nets: members.to_vec(),
        };
    }
    SchNetChainAction::HighlightNet(net.to_owned())
}

fn is_cursor_sch_chain_item_kind(kind: &str) -> bool {
    matches!(kind, "wire" | "bus" | "junction" | "label" | "pin" | "sheet_pin")
}

fn select_cursor_sch_chain_item<F: FnMut(u64) -> Option<String>>(
    hits: &[u64],
    mut kind_of: F,
) -> Option<u64> {
    for &id in hits {
        if let Some(kind) = kind_of(id)
            && is_cursor_sch_chain_item_kind(&kind)
        {
            return Some(id);
        }
    }
    None
}

fn find_chain_for<'a>(
    chains: &'a [(String, Vec<String>)],
    nets: &[String],
) -> Option<(&'a str, &'a [String])> {
    for target in nets {
        if target.is_empty() {
            continue;
        }
        if let Some((name, members)) = chains
            .iter()
            .find(|(_, members)| members.iter().any(|m| m == target))
        {
            return Some((name.as_str(), members.as_slice()));
        }
    }
    None
}

/// Decide the next highlight state for `HighlightNetChain` (`board_inspection_tool.cpp:3006-3075`).
/// Empty/unchained cursor target clears any active chain or ordinary net highlight.
pub(super) fn decide_net_chain_highlight(
    chains: &[(String, Vec<String>)],
    cursor_net: Option<&str>,
    has_any_highlight: bool,
    current_chain: Option<&str>,
) -> NetChainAction {
    let found = cursor_net
        .filter(|s| !s.is_empty())
        .and_then(|net| find_chain_for(chains, &[net.to_owned()]));

    match found {
        None if current_chain.is_some() || has_any_highlight => NetChainAction::Clear,
        None => NetChainAction::NoneFound,
        Some((name, _)) if current_chain == Some(name) => NetChainAction::Clear,
        Some((name, nets)) => NetChainAction::Highlight {
            name: name.to_owned(),
            nets: nets.to_vec(),
        },
    }
}

/// KiCad `board_inspection_tool.cpp:2983` collects `{ PCB_PAD_T, PCB_VIA_T, PCB_TRACE_T,
/// PCB_ARC_T, PCB_SHAPE_T }` at the cursor, excluding zones and ignoring selection.
fn is_cursor_chain_item_kind(id: u64, kind: &str) -> bool {
    crate::engine::is_pad(id)
        || matches!(
            kind,
            "pad"
                | "via"
                | "segment"
                | "track"
                | "arc"
                | "graphic"
                | "gr_line"
                | "gr_rect"
                | "gr_circle"
                | "gr_arc"
                | "gr_poly"
                | "gr_curve"
        )
}

/// Scan visibility-filtered cursor hits in front-to-back order and stop at the first connectable
/// item (`pad`, `via`, `segment`/`track`, `arc`, or graphic shape), skipping non-connectable items
/// like text, zones, and footprints. Stops at the first eligible item even if it has no net/chain.
fn select_cursor_chain_item<F: FnMut(u64) -> Option<String>>(
    hits: &[u64],
    mut kind_of: F,
) -> Option<u64> {
    for &id in hits {
        if crate::engine::is_pad(id) {
            return Some(id);
        }
        if let Some(kind) = kind_of(id)
            && is_cursor_chain_item_kind(id, &kind)
        {
            return Some(id);
        }
    }
    None
}

/// Structured schematic highlight entry preserved across `ToggleNetHighlight`,
/// `ToggleLastNetHighlight`, and `UpdateNetHighlighting` so bus keys, parent buses,
/// repeated-click bus-member state, and net-chain state are never lost or reconstructed
/// from display strings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SchHighlightEntry {
    pub(super) nets: Vec<String>,
    pub(super) conn: Option<String>,
    pub(super) chain: Option<String>,
    pub(super) bus_members: bool,
    pub(super) display_name: Option<String>,
}

impl SchHighlightEntry {
    pub(super) fn scalar(net: &str) -> Self {
        Self {
            nets: vec![net.to_owned()],
            conn: Some(net.to_owned()),
            chain: None,
            bus_members: false,
            display_name: Some(net.to_owned()),
        }
    }
}

/// Active / current / last history for schematic highlighting, mirroring `HighlightMemory`
/// while preserving structured connection/bus/chain state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct SchHighlightHistory {
    pub(super) active: Option<SchHighlightEntry>,
    pub(super) current: Option<SchHighlightEntry>,
    pub(super) last: Option<SchHighlightEntry>,
}

impl SchHighlightHistory {
    pub(super) fn set(&mut self, entry: SchHighlightEntry) {
        if entry.nets.is_empty() {
            self.clear();
            return;
        }
        let same = self.active.as_ref().is_some_and(|a| {
            a.nets.len() == entry.nets.len()
                && a.nets.iter().all(|n| entry.nets.contains(n))
                && a.conn == entry.conn
                && a.chain == entry.chain
                && a.bus_members == entry.bus_members
        });
        if !same
            && let Some(prev) = self.active.take()
        {
            self.last = Some(prev);
        }
        self.current = Some(entry.clone());
        self.active = Some(entry);
    }

    pub(super) fn refresh_active(&mut self, entry: SchHighlightEntry) {
        if entry.nets.is_empty() {
            self.active = None;
            self.current = None;
        } else {
            self.current = Some(entry.clone());
            self.active = Some(entry);
        }
    }

    pub(super) fn clear_cursor(&mut self) {
        if let Some(prev) = self.active.take() {
            self.last = Some(prev);
        }
        self.current = None;
    }

    pub(super) fn clear(&mut self) {
        self.active = None;
        self.current = None;
        self.last = None;
    }

    pub(super) fn toggle_current(&mut self) -> Option<&SchHighlightEntry> {
        let turn_on = self.active.is_none() && self.current.is_some();
        self.active = if turn_on { self.current.clone() } else { None };
        self.active.as_ref()
    }

    pub(super) fn toggle_last(&mut self) -> Option<&SchHighlightEntry> {
        let prev = self.active.take();
        self.active = self.last.take();
        self.current = self.active.clone();
        self.last = prev;
        self.active.as_ref()
    }
}

/// Outcome of pressing schematic Highlight (`\``) on an item or empty space
/// (`sch_editor_control.cpp:1255-1298, 1735-1775`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SchCursorHighlightOutcome {
    Clear,
    Highlight {
        conn: Option<String>,
        chain: Option<String>,
        bus_members: bool,
        nets: Vec<String>,
        display_name: Option<String>,
    },
}

/// Pure KiCad 17.4 schematic cursor-highlight state machine (`sch_editor_control.cpp:1255-1298`).
pub(super) fn decide_sch_cursor_highlight(
    target: Option<&crate::engine::SchHighlightTarget>,
    current_conn: Option<&str>,
    current_bus_members: bool,
    chains: &[(String, Vec<String>)],
) -> SchCursorHighlightOutcome {
    let Some(target) = target else {
        return SchCursorHighlightOutcome::Clear;
    };
    match target {
        crate::engine::SchHighlightTarget::Scalar { net, parent_buses } => {
            let scalar_nets = || {
                let mut out = vec![net.clone()];
                for b in parent_buses {
                    if !out.contains(b) {
                        out.push(b.clone());
                    }
                }
                out
            };
            if current_conn != Some(net.as_str()) {
                SchCursorHighlightOutcome::Highlight {
                    conn: Some(net.clone()),
                    chain: None,
                    bus_members: false,
                    nets: scalar_nets(),
                    display_name: Some(net.clone()),
                }
            } else if let Some((name, chain_nets)) = chains.iter().find(|(_, ns)| ns.iter().any(|n| n == net)) {
                let first = chain_nets.first().cloned();
                SchCursorHighlightOutcome::Highlight {
                    conn: None,
                    chain: Some(name.clone()),
                    bus_members: false,
                    nets: chain_nets.clone(),
                    display_name: first,
                }
            } else {
                SchCursorHighlightOutcome::Highlight {
                    conn: Some(net.clone()),
                    chain: None,
                    bus_members: !current_bus_members,
                    nets: scalar_nets(),
                    display_name: Some(net.clone()),
                }
            }
        }
        crate::engine::SchHighlightTarget::Bus { key, display, members } => {
            let next_bus_members = if current_conn != Some(key.as_str()) {
                false
            } else {
                !current_bus_members
            };
            let mut nets = vec![key.clone()];
            if next_bus_members {
                for m in members {
                    if !nets.contains(m) {
                        nets.push(m.clone());
                    }
                }
            }
            SchCursorHighlightOutcome::Highlight {
                conn: Some(key.clone()),
                chain: None,
                bus_members: next_bus_members,
                nets,
                display_name: Some(display.clone()),
            }
        }
    }
}

impl KicadBloodPane {
    pub(super) fn schematic_root_net_chains_text(&mut self) -> Result<String, String> {
        let root_file = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone());
        if let Some(ref rf) = root_file {
            if let Some(s) = self.sheets.get_mut(&EditorMode::Schematic)
                && is_file(s.doc.path(), rf)
            {
                return s.doc.text();
            }
            if let Some(s) = self
                .parked_schematics
                .values_mut()
                .find(|s| is_file(s.doc.path(), rf))
            {
                return s.doc.text();
            }
            if let Ok(disk) = std::fs::read_to_string(rf) {
                return Ok(disk);
            }
        }
        self.sheet()?.doc.text()
    }

    pub(super) fn highlight_net_chain(&mut self) -> Result<(), String> {
        let sheet = self.sheet()?;
        let (at, near) = (sheet.tools.at(), 5. / sheet.view.px_per_mm());
        self.highlight_chain_at(at, near)
    }
    /// `near` is how far from an item it still means that item.
    pub(super) fn highlight_chain_at(&mut self, at: XY, near: f64) -> Result<(), String> {
        let mode = self.mode();
        if mode == EditorMode::Schematic {
            if self.sheet()?.tools.busy() {
                return Err("Finish or cancel the active tool first.".into());
            }
            if self.after_names(live_probe::Later::Chain(at)) {
                return Ok(());
            }
            let root_text = self.schematic_root_net_chains_text()?;
            let root = sexpr::parse(&root_text)
                .map_err(|e| format!("Failed parsing schematic net chains: {e:?}"))?;
            let chains = parse_schematic_net_chains(&root);

            let (sheet, _filter) = self.picked()?;
            let hits = sheet.doc.hits_seen(at, near, &sheet.scene)?;
            let cursor_hit = select_cursor_sch_chain_item(&hits, |id| {
                sheet.doc.kind(id).ok().map(|k| k.0)
            });
            let cursor_net = match cursor_hit {
                Some(id) => {
                    // Prefer `"Net"` property first (exact net name on wires/labels/junctions).
                    // Fall back to `class_net` for symbol pins and sheet pins (where `properties`
                    // omits `"Net"`), using `bus_alias_item` to exclude buses (whose `class_net`
                    // returns a wildcard like `/D*`) without dropping scalar nets like `/RESET*`.
                    let from_props = sheet.doc.properties(id).ok().and_then(|props| {
                        props
                            .into_iter()
                            .find(|p| p.0 == "Net")
                            .map(|p| p.1)
                            .filter(|s| !s.is_empty())
                    });
                    if from_props.is_some() {
                        from_props
                    } else if matches!(
                        sheet.doc.bus_alias_item(id)?,
                        Some(crate::engine::BusAliasItem::Bus)
                    ) {
                        None
                    } else {
                        sheet.doc.class_net(id)?.filter(|s| !s.is_empty())
                    }
                }
                None => None,
            };
            match decide_sch_net_chain_highlight(&chains, cursor_net.as_deref()) {
                SchNetChainAction::Clear => {
                    sheet.sch_highlight.clear();
                    sheet.highlight_mem.highlight_explicit(None);
                    sheet.highlight_many(&[])?;
                    self.ui.layers.highlighted_net = None;
                    self.message = Some("Cleared net chain highlight".into());
                }
                SchNetChainAction::HighlightChain { name, nets } => {
                    let first = nets.first().cloned();
                    let count = nets.len();
                    let entry = SchHighlightEntry {
                        nets: nets.clone(),
                        conn: None,
                        chain: Some(name.clone()),
                        bus_members: false,
                        display_name: first,
                    };
                    sheet.sch_highlight.set(entry.clone());
                    sheet.highlight_mem.highlight_explicit_many(&nets);
                    self.apply_sch_highlight_entry(Some(&entry))?;
                    self.message = Some(format!(
                        "Highlighted net chain '{name}' ({count} net{})",
                        if count == 1 { "" } else { "s" }
                    ));
                }
                SchNetChainAction::HighlightNet(net) => {
                    let entry = SchHighlightEntry::scalar(&net);
                    sheet.sch_highlight.set(entry.clone());
                    sheet.highlight_mem.highlight_explicit(Some(net.as_str()));
                    self.apply_sch_highlight_entry(Some(&entry))?;
                    self.message = Some(format!("Highlighted net '{net}'"));
                }
            }
            return Ok(());
        }
        if mode != EditorMode::Pcb {
            return Err("Highlight Net Chain is only available on boards and schematics.".into());
        }
        let has_any_highlight = self.ui.layers.highlighted_net.is_some();
        let (sheet, _filter) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }

        // Visibility-only hit test (bypassing Selection Filter and entered-group scope) so a
        // visible track/pad still highlights its chain even when its kind is disabled in the
        // selection filter, and a text/zone above a track does not block it.
        let hits = sheet.doc.hits_seen(at, near, &sheet.scene)?;
        let cursor_hit = select_cursor_chain_item(&hits, |id| {
            sheet.doc.kind(id).ok().map(|k| k.0)
        });
        let cursor_net = cursor_hit.and_then(|id| {
            sheet
                .doc
                .properties(id)
                .ok()?
                .into_iter()
                .find(|p| p.0 == "Net")
                .map(|p| p.1)
                .filter(|s| !s.is_empty())
        });

        let text = sheet.doc.text()?;
        let board = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let chains = parse_net_chains(&board);
        let current_chain = sheet.highlighted_net_chain.clone();
        let any_lit = has_any_highlight || !sheet.scene.lit_nets.is_empty();

        match decide_net_chain_highlight(
            &chains,
            cursor_net.as_deref(),
            any_lit,
            current_chain.as_deref(),
        ) {
            NetChainAction::Clear => {
                sheet.highlighted_net_chain = None;
                sheet.highlight_mem.highlight_explicit(None);
                sheet.highlight_many(&[])?;
                self.ui.layers.highlighted_net = None;
                self.message = Some("Cleared net chain highlight".into());
            }
            NetChainAction::Highlight { name, nets } => {
                let first = nets.first().cloned();
                let count = nets.len();
                sheet.highlight_mem.highlight_explicit_many(&nets);
                sheet.highlight_many(&nets)?;
                sheet.highlighted_net_chain = Some(name.clone());
                self.ui.layers.highlighted_net = first;
                self.message = Some(format!(
                    "Highlighted net chain '{name}' ({count} net{})",
                    if count == 1 { "" } else { "s" }
                ));
            }
            NetChainAction::NoneFound => {
                self.message = Some("No net chain under cursor.".into());
            }
        }
        Ok(())
    }

    /// Highlights the net or bus under the pointer on a sheet, which was `at` when it was asked for.
    pub(super) fn highlight_on_sheet(&mut self, at: Option<XY>) -> Result<(), String> {
        let near = 5. / self.sheet()?.view.px_per_mm();
        self.highlight_near(at, near)
    }
    pub(super) fn highlight_near(&mut self, at: Option<XY>, near: f64) -> Result<(), String> {
        if at.is_some() && self.after_names(live_probe::Later::Highlight(at)) {
            return Ok(());
        }
        let chains = self
            .schematic_root_net_chains_text()
            .ok()
            .and_then(|txt| sexpr::parse(&txt).ok())
            .map(|root| parse_schematic_net_chains(&root))
            .unwrap_or_default();
        let sheet = self.sheet()?;
        let hits = match at {
            Some(at) => sheet.doc.hits_seen(at, near, &sheet.scene)?,
            None => vec![],
        };
        let mut target = None;
        for id in hits {
            target = sheet.doc.sch_highlight_target(id)?;
            if target.is_none() {
                let net = sheet.doc.properties(id).ok().and_then(|p| p.into_iter().find(|p| p.0 == "Net")).map(|p| p.1);
                target = net.filter(|n| !n.is_empty()).map(|net| crate::engine::SchHighlightTarget::Scalar { net, parent_buses: vec![] });
            }
            if target.is_some() {
                break;
            }
        }
        match decide_sch_cursor_highlight(target.as_ref(), sheet.highlighted_sch_conn.as_deref(), sheet.highlight_bus_members, &chains) {
            SchCursorHighlightOutcome::Clear => {
                sheet.sch_highlight.clear_cursor();
                let shown = sheet.highlight_mem.highlight_cursor(None).to_vec();
                sheet.highlight_many(&shown)?;
                self.ui.layers.highlighted_net = None;
            }
            SchCursorHighlightOutcome::Highlight { conn, chain, bus_members, nets, display_name } => {
                let entry = SchHighlightEntry { nets: nets.clone(), conn, chain, bus_members, display_name };
                sheet.sch_highlight.set(entry.clone());
                sheet.highlight_mem.highlight_explicit_many(&nets);
                self.apply_sch_highlight_entry(Some(&entry))?;
            }
        }
        Ok(())
    }

    /// Clear any active net or net-chain highlight and highlight history
    /// (`eeschema.EditorControl.clearHighlight`, `sch_editor_control.cpp:1405-1414`;
    /// `pcbnew.EditorControl.clearHighlight`, `board_inspection_tool.cpp:3094-3115`).
    pub(super) fn clear_highlight(&mut self) -> Result<(), String> {
        if !matches!(self.mode(), EditorMode::Schematic | EditorMode::Pcb) {
            return Err("Clear Net Highlight is only available on boards and schematics.".into());
        }
        let had_layer_highlight = self.ui.layers.highlighted_net.is_some();
        let sheet = self.sheet()?;
        let had_any = had_layer_highlight
            || sheet.highlighted_net_chain.is_some()
            || sheet.highlighted_sch_conn.is_some()
            || !sheet.scene.lit_nets.is_empty();
        sheet.highlighted_net_chain = None;
        sheet.highlighted_sch_conn = None;
        sheet.highlight_bus_members = false;
        sheet.sch_highlight.clear();
        sheet.highlight_mem.clear();
        sheet.highlight_many(&[])?;
        self.ui.layers.highlighted_net = None;
        self.message = Some(if had_any {
            "Cleared net highlight".into()
        } else {
            "No net highlight active".into()
        });
        Ok(())
    }

    /// Apply a structured schematic highlight entry (or clear when `None`) without losing
    /// connection, net-chain, or bus-member state.
    pub(super) fn apply_sch_highlight_entry(
        &mut self,
        entry: Option<&SchHighlightEntry>,
    ) -> Result<(), String> {
        let sheet = self.sheet()?;
        match entry {
            Some(entry) if !entry.nets.is_empty() => {
                sheet.highlight_many(&entry.nets)?;
                sheet.highlighted_sch_conn = entry.conn.clone();
                sheet.highlighted_net_chain = entry.chain.clone();
                sheet.highlight_bus_members = entry.bus_members;
                self.ui.layers.highlighted_net = entry.display_name.clone();
            }
            _ => {
                sheet.highlight_many(&[])?;
                self.ui.layers.highlighted_net = None;
            }
        }
        Ok(())
    }

    /// Re-evaluate the active schematic net, bus, or net-chain highlight against the current sheet
    /// (`eeschema.EditorControl.updateNetHighlighting`, `sch_editor_control.cpp:1721-1755`).
    pub(super) fn update_net_highlighting(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Update Net Highlighting is only available in the Schematic Editor.".into());
        }
        if self.after_names(live_probe::Later::UpdateHighlight) {
            return Ok(());
        }
        let active_entry = self.sheet()?.sch_highlight.active.clone();
        if let Some(entry) = active_entry {
            if let Some(chain_name) = entry.chain.clone() {
                let root_text = self.schematic_root_net_chains_text()?;
                let root = sexpr::parse(&root_text)
                    .map_err(|e| format!("Failed parsing schematic net chains: {e:?}"))?;
                let chains = parse_schematic_net_chains(&root);
                if let Some((_, nets)) = chains.into_iter().find(|(n, _)| n == &chain_name) {
                    let updated = SchHighlightEntry {
                        display_name: nets.first().cloned(),
                        nets: nets.clone(),
                        conn: None,
                        chain: Some(chain_name),
                        bus_members: false,
                    };
                    let sheet = self.sheet()?;
                    sheet.sch_highlight.refresh_active(updated.clone());
                    sheet.highlight_mem.highlight_explicit_many(&nets);
                    self.apply_sch_highlight_entry(Some(&updated))?;
                } else {
                    let sheet = self.sheet()?;
                    sheet.sch_highlight.clear();
                    sheet.highlight_mem.highlight_explicit(None);
                    self.apply_sch_highlight_entry(None)?;
                }
                return Ok(());
            }
            if let Some(conn) = entry.conn.clone() {
                let nets = self.sheet()?.doc.sch_highlight_nets_for(&conn, entry.bus_members)?;
                let mut updated = entry;
                if !nets.is_empty() {
                    updated.nets = nets;
                }
                let sheet = self.sheet()?;
                sheet.sch_highlight.refresh_active(updated.clone());
                sheet.highlight_mem.highlight_explicit_many(&updated.nets);
                self.apply_sch_highlight_entry(Some(&updated))?;
            } else {
                self.apply_sch_highlight_entry(Some(&entry))?;
            }
            return Ok(());
        }
        let active_net = self.ui.layers.highlighted_net.clone();
        if let Some(net) = active_net {
            let entry = SchHighlightEntry::scalar(&net);
            let sheet = self.sheet()?;
            sheet.sch_highlight.refresh_active(entry.clone());
            self.apply_sch_highlight_entry(Some(&entry))?;
        } else {
            self.apply_sch_highlight_entry(None)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn parses_chains_and_toggles_highlight_matching_kicad() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (net 1 "SIG_A")
                (net 2 "SIG_B")
                (net 3 "CLK_1")
                (net 4 "CLK_2")
                (net_chains
                    (net_chain (name "DATA_CHAIN") (members (net 1) (member (net "SIG_B"))))
                    (net_chain (name "CLK_CHAIN") (members (net "CLK_1") (net "CLK_2")))
                    (net_chain (name "QUOTED_ZERO") (members (net "0") (net "CLK_2")))))"#,
        )
        .unwrap();

        let chains = parse_net_chains(&board);
        assert_eq!(chains.len(), 3);
        assert_eq!(chains[0], ("DATA_CHAIN".into(), vec!["SIG_A".into(), "SIG_B".into()]));
        // Quoted (net "0") stays literal "0" rather than looking up integer net 0.
        assert_eq!(chains[2].1[0], "0");

        // Highlight DATA_CHAIN from cursor item on SIG_B.
        assert_eq!(
            decide_net_chain_highlight(&chains, Some("SIG_B"), false, None),
            NetChainAction::Highlight {
                name: "DATA_CHAIN".into(),
                nets: vec!["SIG_A".into(), "SIG_B".into()],
            }
        );

        // Same chain again toggles off.
        assert_eq!(
            decide_net_chain_highlight(&chains, Some("SIG_A"), true, Some("DATA_CHAIN")),
            NetChainAction::Clear
        );

        // Empty cursor while a chain is highlighted toggles off.
        assert_eq!(
            decide_net_chain_highlight(&chains, None, true, Some("DATA_CHAIN")),
            NetChainAction::Clear
        );

        // Switching directly to another chain highlights the new chain.
        assert_eq!(
            decide_net_chain_highlight(&chains, Some("CLK_1"), true, Some("DATA_CHAIN")),
            NetChainAction::Highlight {
                name: "CLK_CHAIN".into(),
                nets: vec!["CLK_1".into(), "CLK_2".into()],
            }
        );

        // Empty cursor with only an ordinary net highlight active clears highlight
        // (matching `board_inspection_tool.cpp:3040-3075`).
        assert_eq!(
            decide_net_chain_highlight(&chains, None, true, None),
            NetChainAction::Clear
        );

        // Unchained net with no active highlight -> NoneFound.
        assert_eq!(
            decide_net_chain_highlight(&chains, Some("OTHER"), false, None),
            NetChainAction::NoneFound
        );

        // Zones and footprints are excluded from cursor collection; pads/vias/tracks/arcs/shapes allowed.
        assert!(!is_cursor_chain_item_kind(1, "zone"));
        assert!(!is_cursor_chain_item_kind(1, "footprint"));
        assert!(is_cursor_chain_item_kind(1, "segment"));
        assert!(is_cursor_chain_item_kind(1, "via"));
        assert!(is_cursor_chain_item_kind(1, "arc"));
        assert!(is_cursor_chain_item_kind(1, "pad"));
        assert!(is_cursor_chain_item_kind(1, "gr_line"));

        // Visibility-only hit scan skips non-connectable items (text/zone/footprint) above a track,
        // and stops at the first connectable item even if a chained track lies beneath it.
        let kinds = |id: u64| match id {
            10 => Some("text".to_owned()),
            11 => Some("zone".to_owned()),
            12 => Some("footprint".to_owned()),
            13 => Some("segment".to_owned()),
            14 => Some("via".to_owned()),
            _ => None,
        };
        assert_eq!(select_cursor_chain_item(&[10, 11, 12, 13, 14], kinds), Some(13));
        assert_eq!(select_cursor_chain_item(&[14, 13], kinds), Some(14));
        assert_eq!(select_cursor_chain_item(&[10, 11, 12], kinds), None);
    }

    #[test]
    fn parses_schematic_net_chains_and_matches_kicad_behavior() {
        let sch = sexpr::parse(
            r#"(kicad_sch (version 20261130)
                (net_chain "CLK_CHAIN"
                    (from "U1" "1")
                    (to "U2" "4")
                    (net_class "Clock")
                    (color 255 0 0 1)
                    (nets "/CLK_A" "/CLK_B" "/CLK_A")
                )
                (net_chain "EMPTY_CHAIN" (from "U1" "2"))
            )"#,
        )
        .unwrap();
        let chains = parse_schematic_net_chains(&sch);
        assert_eq!(chains.len(), 1);
        assert_eq!(
            chains[0],
            ("CLK_CHAIN".into(), vec!["/CLK_A".into(), "/CLK_B".into()])
        );

        assert_eq!(
            decide_sch_net_chain_highlight(&chains, Some("/CLK_B")),
            SchNetChainAction::HighlightChain {
                name: "CLK_CHAIN".into(),
                nets: vec!["/CLK_A".into(), "/CLK_B".into()],
            }
        );
        assert_eq!(
            decide_sch_net_chain_highlight(&chains, Some("/UNGROUPED")),
            SchNetChainAction::HighlightNet("/UNGROUPED".into())
        );
        assert_eq!(
            decide_sch_net_chain_highlight(&chains, None),
            SchNetChainAction::Clear
        );

        let sch_kinds = |id: u64| match id {
            1 => Some("text".to_owned()),
            2 => Some("graphic".to_owned()),
            3 => Some("symbol".to_owned()),
            4 => Some("wire".to_owned()),
            5 => Some("label".to_owned()),
            6 => Some("pin".to_owned()),
            7 => Some("sheet_pin".to_owned()),
            _ => None,
        };
        assert_eq!(select_cursor_sch_chain_item(&[1, 2, 3, 4, 5], sch_kinds), Some(4));
        assert_eq!(select_cursor_sch_chain_item(&[6, 4], sch_kinds), Some(6));
        assert_eq!(select_cursor_sch_chain_item(&[7, 4], sch_kinds), Some(7));
        assert_eq!(select_cursor_sch_chain_item(&[1, 2, 3], sch_kinds), None);
    }

    #[test]
    fn sch_cursor_highlight_cycles_bus_members_and_net_chains() {
        use crate::engine::SchHighlightTarget;
        let chains = vec![("SPI".into(), vec!["/MOSI".into(), "/MISO".into()])];
        let bus = SchHighlightTarget::Bus {
            key: "\x1fbus:D[0..1]".into(),
            display: "D[0..1]".into(),
            members: vec!["/D0".into(), "/D1".into()],
        };
        let scalar_chain = SchHighlightTarget::Scalar { net: "/MOSI".into(), parent_buses: vec![] };
        let scalar_plain = SchHighlightTarget::Scalar { net: "/CLK".into(), parent_buses: vec![] };
        let scalar_in_bus = SchHighlightTarget::Scalar {
            net: "/D0".into(),
            parent_buses: vec!["\x1fbus:D[0..1]".into()],
        };

        // Scalar member of a bus: 1st press lights the scalar net AND its parent bus (not /D1).
        let sb1 = decide_sch_cursor_highlight(Some(&scalar_in_bus), None, false, &chains);
        assert_eq!(
            sb1,
            SchCursorHighlightOutcome::Highlight {
                conn: Some("/D0".into()),
                chain: None,
                bus_members: false,
                nets: vec!["/D0".into(), "\x1fbus:D[0..1]".into()],
                display_name: Some("/D0".into()),
            }
        );

        // Bus: 1st press highlights bus only; 2nd toggles members on; 3rd toggles members off.
        let r1 = decide_sch_cursor_highlight(Some(&bus), None, false, &chains);
        assert_eq!(
            r1,
            SchCursorHighlightOutcome::Highlight {
                conn: Some("\x1fbus:D[0..1]".into()),
                chain: None,
                bus_members: false,
                nets: vec!["\x1fbus:D[0..1]".into()],
                display_name: Some("D[0..1]".into()),
            }
        );
        let r2 = decide_sch_cursor_highlight(Some(&bus), Some("\x1fbus:D[0..1]"), false, &chains);
        assert_eq!(
            r2,
            SchCursorHighlightOutcome::Highlight {
                conn: Some("\x1fbus:D[0..1]".into()),
                chain: None,
                bus_members: true,
                nets: vec!["\x1fbus:D[0..1]".into(), "/D0".into(), "/D1".into()],
                display_name: Some("D[0..1]".into()),
            }
        );
        let r3 = decide_sch_cursor_highlight(Some(&bus), Some("\x1fbus:D[0..1]"), true, &chains);
        assert_eq!(r3, r1);

        // Scalar in chain: 1st highlights scalar; 2nd upgrades to chain (clearing conn); 3rd returns to scalar.
        let c1 = decide_sch_cursor_highlight(Some(&scalar_chain), None, false, &chains);
        assert_eq!(
            c1,
            SchCursorHighlightOutcome::Highlight {
                conn: Some("/MOSI".into()),
                chain: None,
                bus_members: false,
                nets: vec!["/MOSI".into()],
                display_name: Some("/MOSI".into()),
            }
        );
        let c2 = decide_sch_cursor_highlight(Some(&scalar_chain), Some("/MOSI"), false, &chains);
        assert_eq!(
            c2,
            SchCursorHighlightOutcome::Highlight {
                conn: None,
                chain: Some("SPI".into()),
                bus_members: false,
                nets: vec!["/MOSI".into(), "/MISO".into()],
                display_name: Some("/MOSI".into()),
            }
        );
        let c3 = decide_sch_cursor_highlight(Some(&scalar_chain), None, false, &chains);
        assert_eq!(c3, c1);

        // Plain scalar (no chain): 2nd press keeps it highlighted and toggles bus_members flag.
        let p2 = decide_sch_cursor_highlight(Some(&scalar_plain), Some("/CLK"), false, &chains);
        assert_eq!(
            p2,
            SchCursorHighlightOutcome::Highlight {
                conn: Some("/CLK".into()),
                chain: None,
                bus_members: true,
                nets: vec!["/CLK".into()],
                display_name: Some("/CLK".into()),
            }
        );

        // Empty space clears.
        assert_eq!(
            decide_sch_cursor_highlight(None, Some("/CLK"), true, &chains),
            SchCursorHighlightOutcome::Clear
        );
    }

    #[test]
    fn sch_highlight_history_preserves_bus_parent_and_chain_state_across_toggles_and_updates() {
        let chains = vec![("pair".into(), vec!["A".into(), "B".into()])];
        let mut hist = SchHighlightHistory::default();

        // 1. Chain: press A twice -> chain active with conn=None, chain=Some("pair").
        let a_target = crate::engine::SchHighlightTarget::Scalar {
            net: "A".into(),
            parent_buses: vec!["\x1fbus:name:D[0..1]".into()],
        };
        let step1 = decide_sch_cursor_highlight(Some(&a_target), None, false, &chains);
        let SchCursorHighlightOutcome::Highlight { conn, chain, bus_members, nets, display_name } = step1 else {
            panic!("expected scalar highlight");
        };
        hist.set(SchHighlightEntry { nets, conn, chain, bus_members, display_name });
        let cur = hist.active.as_ref().unwrap();
        // UpdateNetHighlighting preserves parent buses on scalar net A.
        assert_eq!(cur.nets, vec!["A".to_owned(), "\x1fbus:name:D[0..1]".to_owned()]);

        let step2 = decide_sch_cursor_highlight(
            Some(&a_target),
            cur.conn.as_deref(),
            cur.bus_members,
            &chains,
        );
        let SchCursorHighlightOutcome::Highlight { conn, chain, bus_members, nets, display_name } = step2 else {
            panic!("expected chain highlight");
        };
        hist.set(SchHighlightEntry { nets, conn, chain, bus_members, display_name });
        assert_eq!(hist.active.as_ref().unwrap().chain.as_deref(), Some("pair"));
        assert_eq!(hist.active.as_ref().unwrap().conn, None);

        // Toggle Current OFF -> ON restores chain state (conn=None, chain=Some("pair")).
        assert!(hist.toggle_current().is_none());
        let restored = hist.toggle_current().expect("chain restored").clone();
        assert_eq!(restored.chain.as_deref(), Some("pair"));
        assert_eq!(restored.conn, None);
        assert_eq!(restored.nets, vec!["A".to_owned(), "B".to_owned()]);

        // Next press on A cycles back to single net A + parent bus (not chain again).
        let step3 = decide_sch_cursor_highlight(
            Some(&a_target),
            restored.conn.as_deref(),
            restored.bus_members,
            &chains,
        );
        assert!(matches!(
            step3,
            SchCursorHighlightOutcome::Highlight { ref conn, chain: None, .. } if conn.as_deref() == Some("A")
        ));

        // 2. Bus: press D[0..1] twice -> active keeps internal bus key, members, and bus_members=true.
        let bus_target = crate::engine::SchHighlightTarget::Bus {
            key: "\x1fbus:name:D[0..1]".into(),
            display: "D[0..1]".into(),
            members: vec!["D0".into(), "D1".into()],
        };
        let b1 = decide_sch_cursor_highlight(Some(&bus_target), None, false, &chains);
        let SchCursorHighlightOutcome::Highlight { conn, chain, bus_members, nets, display_name } = b1 else {
            panic!("expected bus press 1");
        };
        hist.set(SchHighlightEntry { nets, conn, chain, bus_members, display_name });
        let cur_b1 = hist.active.as_ref().unwrap();
        let b2 = decide_sch_cursor_highlight(
            Some(&bus_target),
            cur_b1.conn.as_deref(),
            cur_b1.bus_members,
            &chains,
        );
        let SchCursorHighlightOutcome::Highlight { conn, chain, bus_members, nets, display_name } = b2 else {
            panic!("expected bus press 2");
        };
        hist.set(SchHighlightEntry { nets, conn, chain, bus_members, display_name });
        let cur_b2 = hist.active.as_ref().unwrap().clone();
        assert_eq!(cur_b2.nets, vec!["\x1fbus:name:D[0..1]".to_owned(), "D0".to_owned(), "D1".to_owned()]);
        assert_eq!(cur_b2.display_name.as_deref(), Some("D[0..1]"));
        assert!(cur_b2.bus_members);

        // Toggle Last swaps back to press 1 (bus_members=false), then back to press 2 (bus_members=true).
        let prev = hist.toggle_last().expect("press 1").clone();
        assert!(!prev.bus_members);
        assert_eq!(prev.nets, vec!["\x1fbus:name:D[0..1]".to_owned()]);
        let back = hist.toggle_last().expect("press 2").clone();
        assert!(back.bus_members);
        assert_eq!(back.nets, cur_b2.nets);
    }
}
