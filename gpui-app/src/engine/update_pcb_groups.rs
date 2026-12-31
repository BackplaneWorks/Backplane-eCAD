//! Step 5c Part A: transfer schematic/netlist symbol groups onto the PCB during
//! Update PCB from Schematic (`F8`) and Import Netlist (`pcbnew.EditorControl.importNetlist`).
//!
//! Mirrors KiCad 17.4 (`aa7c2c7203`):
//! - `eeschema/netlist_exporters/netlist_exporter_xml.cpp` (`makeGroups`)
//! - `pcbnew/netlist_reader/kicad_netlist_reader.cpp` (group parsing + `KIID::FromName`)
//! - `pcbnew/netlist_reader/pcb_netlist.cpp` (`ApplyGroupMembership`)
//! - `pcbnew/netlist_reader/board_netlist_updater.cpp` (`updateFootprintGroup`, `updateGroups`)

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use super::update_pcb::{BoardUpdate, Part, Schematic, UpdateKind, UpdateLine, normalize_kiid_path, word};
use super::{Doc, KB_ITEM_GROUP, R, Raw};
use crate::editors::schematic_hierarchy::{HierarchyTree, SheetNode};
use crate::editors::sexpr::{Sexpr, atom, list, quote};

/// A symbol group extracted from either the live schematic hierarchy or a `.net` file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct NetlistGroup {
    pub name: String,
    /// Board group UUID (lowercase). For instance-path UUIDs (`/...`), derived deterministically
    /// with `kiid_from_name` matching KiCad 17.4's `KIID::FromName`.
    pub uuid: String,
    /// Optional design-block library link (`Library:Block`), empty if unlinked.
    pub lib_id: String,
    /// Member paths as normalized `/uuid` or `/sheet_uuid/.../uuid` (or bare UUIDs from `.net`).
    pub members: Vec<String>,
}

/// KiCad's fixed namespace UUID for `KIID::FromName` (`common/kiid.cpp:240`):
/// `8b8b58e2-3d21-4a24-9dcf-42e0f14001a2`.
const KIID_NAMESPACE: [u8; 16] = [
    0x8b, 0x8b, 0x58, 0xe2, 0x3d, 0x21, 0x4a, 0x24, 0x9d, 0xcf, 0x42, 0xe0, 0xf1, 0x40, 0x01, 0xa2,
];

/// Compute KiCad 17.4's `KIID::FromName(aName)`: RFC 4122 UUID v5 (SHA-1) in `KIID_NAMESPACE`.
pub(super) fn kiid_from_name(name: &str) -> String {
    let mut input = Vec::with_capacity(16 + name.len());
    input.extend_from_slice(&KIID_NAMESPACE);
    input.extend_from_slice(name.as_bytes());
    let mut digest = sha1(&input);
    // Set version = 5 (0101xxxx) and RFC 4122 variant (10xxxxxx).
    digest[6] = (digest[6] & 0x0f) | 0x50;
    digest[8] = (digest[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        digest[0],
        digest[1],
        digest[2],
        digest[3],
        digest[4],
        digest[5],
        digest[6],
        digest[7],
        digest[8],
        digest[9],
        digest[10],
        digest[11],
        digest[12],
        digest[13],
        digest[14],
        digest[15],
    )
}

/// Minimal FIPS 180-4 SHA-1 implementation for `kiid_from_name` (avoids adding external crates).
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word_bytes) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word_bytes[0], word_bytes[1], word_bytes[2], word_bytes[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, &val) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&val.to_be_bytes());
    }
    out
}

/// Human-readable sheet path matching KiCad's `SCH_SHEET_PATH::PathHumanReadable()` (e.g. `"/Ch1/"`).
fn human_readable_sheet_path(tree: &HierarchyTree, node: &SheetNode) -> String {
    if node.depth == 0 {
        return "/".into();
    }
    let bp = node.board_path();
    let segs: Vec<&str> = bp.split('/').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return "/".into();
    }
    let mut parts = Vec::with_capacity(segs.len());
    let mut prefix = String::new();
    for seg in segs {
        prefix.push('/');
        prefix.push_str(seg);
        if let Some(anc) = tree.nodes.iter().find(|n| n.board_path() == prefix) {
            parts.push(anc.name.as_str());
        } else {
            parts.push(seg);
        }
    }
    format!("/{}/", parts.join("/"))
}

/// Resolve a `.net` or schematic group UUID string into its board `PCB_GROUP` UUID
/// (`kicad_netlist_reader.cpp:907`).
pub(super) fn resolve_group_uuid(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.starts_with('/') {
        let norm = normalize_kiid_path(trimmed);
        if norm.is_empty() {
            String::new()
        } else {
            kiid_from_name(&norm)
        }
    } else {
        trimmed.to_ascii_lowercase()
    }
}

/// Extract all schematic groups across the hierarchy, matching KiCad 17.4's
/// `NETLIST_EXPORTER_XML::makeGroups` (`netlist_exporter_xml.cpp:811-890`).
pub(super) fn extract_schematic_groups(read: &Schematic) -> Vec<NetlistGroup> {
    let tree = &read.tree;
    let sheets: BTreeMap<&std::path::Path, &Sexpr> =
        read.files.iter().map(|(p, s)| (p.as_path(), s)).collect();

    let mut file_visits: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for node in tree.nodes.iter().filter(|n| !n.missing && !n.looped) {
        let key = node.file.canonicalize().unwrap_or_else(|_| node.file.clone());
        *file_visits.entry(key).or_insert(0) += 1;
    }

    let mut out = Vec::new();
    for node in tree.nodes.iter().filter(|n| !n.missing && !n.looped) {
        let Some(sheet) = sheets.get(node.file.as_path()) else {
            continue;
        };
        let key = node.file.canonicalize().unwrap_or_else(|_| node.file.clone());
        let repeated = file_visits.get(&key).copied().unwrap_or(0) > 1;
        let here = node.board_path();

        let symbol_uuids: BTreeSet<String> = sheet
            .all("symbol")
            .filter_map(|s| {
                let u = word(s, "uuid").to_ascii_lowercase();
                (!u.is_empty()).then_some(u)
            })
            .collect();
        let group_uuids: BTreeSet<String> = sheet
            .all("group")
            .filter_map(|g| {
                let u = word(g, "uuid").to_ascii_lowercase();
                (!u.is_empty()).then_some(u)
            })
            .collect();
        let sheet_uuids: BTreeSet<String> = sheet
            .all("sheet")
            .filter_map(|s| {
                let u = word(s, "uuid").to_ascii_lowercase();
                (!u.is_empty()).then_some(u)
            })
            .collect();

        for group in sheet.all("group") {
            let raw_uuid = word(group, "uuid").to_ascii_lowercase();
            if raw_uuid.is_empty() {
                continue;
            }
            let base_name = group.arg(0);
            let name = if repeated {
                format!("{base_name} ({})", human_readable_sheet_path(tree, node))
            } else {
                base_name
            };
            let group_path = normalize_kiid_path(&format!("{here}/{raw_uuid}"));
            let uuid = resolve_group_uuid(&group_path);
            let lib_id = word(group, "lib_id");

            let mut members = Vec::new();
            if let Some(mnode) = group.get("members") {
                for item in mnode.items().iter().skip(1) {
                    let mu = item.text().trim().to_ascii_lowercase();
                    if mu.is_empty() {
                        continue;
                    }
                    if symbol_uuids.contains(&mu) || group_uuids.contains(&mu) {
                        members.push(normalize_kiid_path(&format!("{here}/{mu}")));
                    } else if sheet_uuids.contains(&mu) {
                        // A schematic group containing a `(sheet ...)` expands to all symbols
                        // in that sub-sheet and its descendants (`netlist_exporter_xml.cpp:868`).
                        let sub_prefix = normalize_kiid_path(&format!("{here}/{mu}"));
                        let sub_prefix_slash = format!("{sub_prefix}/");
                        for desc in tree.nodes.iter().filter(|n| !n.missing && !n.looped) {
                            let dbp = normalize_kiid_path(desc.board_path());
                            if dbp == sub_prefix || dbp.starts_with(&sub_prefix_slash) {
                                if let Some(dsheet) = sheets.get(desc.file.as_path()) {
                                    for sym in dsheet.all("symbol") {
                                        let su = word(sym, "uuid").to_ascii_lowercase();
                                        if !su.is_empty() {
                                            members.push(normalize_kiid_path(&format!("{dbp}/{su}")));
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }

            out.push(NetlistGroup { name, uuid, lib_id, members });
        }
    }
    out
}

/// Parse `(groups (group ...))` from a standalone KiCad `.net` S-expression netlist
/// (`kicad_netlist_reader.cpp:880-976`).
pub(super) fn read_netlist_groups(netlist: &Sexpr) -> Vec<NetlistGroup> {
    let mut out = Vec::new();
    let Some(groups_node) = netlist.get("groups") else {
        return out;
    };
    for g in groups_node.all("group") {
        let name = word(g, "name");
        let raw_uuid = word(g, "uuid");
        if raw_uuid.is_empty() {
            continue;
        }
        let uuid = resolve_group_uuid(&raw_uuid);
        let lib_id = word(g, "lib_id");
        let mut members = Vec::new();
        if let Some(mnode) = g.get("members") {
            for m in mnode.all("member") {
                let mu = word(m, "uuid");
                let norm = normalize_kiid_path(&mu);
                if !norm.is_empty() {
                    members.push(norm);
                }
            }
        }
        out.push(NetlistGroup { name, uuid, lib_id, members });
    }
    out
}

#[derive(Clone, Debug)]
struct BoardGroupState {
    raw: Option<Raw>,
    orig: Option<Sexpr>,
    orig_was_empty: bool,
    name: String,
    uuid: String,
    lib_id: String,
    locked: bool,
    members: Vec<String>,
    dissolved: bool,
}

impl BoardGroupState {
    fn from_existing(raw: Raw, node: Sexpr) -> Option<Self> {
        let uuid = word(&node, "uuid").to_ascii_lowercase();
        if uuid.is_empty() {
            return None;
        }
        let name = node.arg(0);
        let lib_id = word(&node, "lib_id");
        let locked = node.flag("locked");
        let members: Vec<String> = node
            .get("members")
            .map(|m| {
                m.items()
                    .iter()
                    .skip(1)
                    .map(|c| c.text().trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let orig_was_empty = members.is_empty();
        Some(Self {
            raw: Some(raw),
            orig: Some(node),
            orig_was_empty,
            name,
            uuid,
            lib_id,
            locked,
            members,
            dissolved: false,
        })
    }

    fn to_sexpr(&self) -> Sexpr {
        let mut sorted_members = self.members.clone();
        sorted_members.sort();
        sorted_members.dedup();
        let m_atoms: Vec<Sexpr> = sorted_members.iter().map(|u| quote(u)).collect();
        let members_node = list("members", m_atoms);

        // Point 3: for an existing group, edit the original node in place so custom
        // properties `(property ...)` and any unknown keys are preserved untouched.
        if let Some(orig) = &self.orig {
            let mut node = orig.clone();
            let items = node.items_mut();
            if items.len() >= 2 && matches!(items[1], Sexpr::Atom(_)) {
                items[1] = quote(&self.name);
            } else if !items.is_empty() {
                items.insert(1, quote(&self.name));
            }
            // Update or remove `(lib_id ...)`.
            if self.lib_id.is_empty() {
                items.retain(|c| c.key() != "lib_id");
            } else if let Some(slot) = items.iter_mut().find(|c| c.key() == "lib_id") {
                *slot = list("lib_id", [quote(&self.lib_id)]);
            } else if let Some(mpos) = items.iter().position(|c| c.key() == "members") {
                items.insert(mpos, list("lib_id", [quote(&self.lib_id)]));
            } else {
                items.push(list("lib_id", [quote(&self.lib_id)]));
            }
            // Update `(members ...)`.
            if let Some(slot) = items.iter_mut().find(|c| c.key() == "members") {
                *slot = members_node;
            } else {
                items.push(members_node);
            }
            return node;
        }

        // New group: KiCad 17.4 order — name, uuid, locked, lib_id, sorted members.
        let mut children = Vec::new();
        children.push(quote(&self.name));
        children.push(list("uuid", [quote(&self.uuid)]));
        if self.locked {
            children.push(list("locked", [atom("yes")]));
        }
        if !self.lib_id.is_empty() {
            children.push(list("lib_id", [quote(&self.lib_id)]));
        }
        children.push(members_node);
        list("group", children)
    }

    fn changed_from_orig(&self) -> bool {
        let Some(orig) = &self.orig else {
            return true;
        };
        let orig_name = orig.arg(0);
        let orig_lib_id = word(orig, "lib_id");
        let orig_members: BTreeSet<String> = orig
            .get("members")
            .map(|m| {
                m.items()
                    .iter()
                    .skip(1)
                    .map(|c| c.text().trim().to_ascii_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let cur_members: BTreeSet<String> = self.members.iter().cloned().collect();
        orig_name != self.name || orig_lib_id != self.lib_id || orig_members != cur_members
    }
}

/// Dissolve `board_groups[idx]` and strip its UUID from every other surviving board group's
/// `members` list so no dead reference stays behind (Point 4a).
fn dissolve_group(board_groups: &mut [BoardGroupState], idx: usize) {
    let gone_uuid = board_groups[idx].uuid.clone();
    board_groups[idx].members.clear();
    board_groups[idx].dissolved = true;
    for (i, gs) in board_groups.iter_mut().enumerate() {
        if i != idx && !gs.dissolved {
            gs.members.retain(|m| m != &gone_uuid);
        }
    }
}

/// Apply group transfers (`updateFootprintGroup` + `updateGroups`) into `out.batch` and `out.lines`.
///
/// Returns the UUIDs of newly created board groups in creation order (`added_groups`), matching
/// KiCad 17.4's `BOARD_NETLIST_UPDATER::GetAddedGroups()` for Step 5c Part B.
pub(super) fn plan_group_transfers(
    doc: &Doc,
    groups: &[NetlistGroup],
    parts: &[Part],
    // `(part_idx, fp_uuid_lowercase)` for every matched existing footprint and every newly added footprint.
    part_fps: &[(usize, String)],
    // UUIDs (lowercase) of footprints being deleted in `out.batch.gone`.
    deleted_fp_uuids: &BTreeSet<String>,
    out: &mut BoardUpdate,
) -> R<Vec<String>> {
    // 1. Build symbol-path -> NetlistGroup index (`NETLIST::ApplyGroupMembership`).
    //    Also index bare symbol UUIDs when a `.net` member has only a single UUID segment.
    let mut by_member_path: BTreeMap<String, usize> = BTreeMap::new();
    let mut by_member_bare: BTreeMap<String, usize> = BTreeMap::new();
    let mut netlist_group_by_uuid: BTreeMap<String, usize> = BTreeMap::new();
    for (gi, g) in groups.iter().enumerate() {
        if !g.uuid.is_empty() {
            netlist_group_by_uuid.insert(g.uuid.clone(), gi);
        }
        for m in &g.members {
            let norm = normalize_kiid_path(m);
            if norm.is_empty() {
                continue;
            }
            by_member_path.insert(norm.clone(), gi);
            let segs: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
            if segs.len() == 1 {
                by_member_bare.insert(segs[0].to_ascii_lowercase(), gi);
            }
        }
    }

    // 2. Load all existing `(group ...)` items on the board.
    let mut board_groups: Vec<BoardGroupState> = Vec::new();
    let mut group_idx_by_uuid: BTreeMap<String, usize> = BTreeMap::new();
    for raw in doc.items.iter().filter(|t| t.kind == KB_ITEM_GROUP) {
        let node = doc.expression(*raw)?;
        if let Some(gs) = BoardGroupState::from_existing(*raw, node) {
            let idx = board_groups.len();
            group_idx_by_uuid.insert(gs.uuid.clone(), idx);
            board_groups.push(gs);
        }
    }

    // Helper: find which surviving board group currently contains `item_uuid`.
    let find_parent = |groups_vec: &[BoardGroupState], item_uuid: &str| -> Option<usize> {
        groups_vec
            .iter()
            .enumerate()
            .find(|(_, g)| !g.dissolved && g.members.iter().any(|m| m == item_uuid))
            .map(|(i, _)| i)
    };

    // 3. Pass 1 (`updateFootprintGroup`, `board_netlist_updater.cpp:1017-1135`).
    let mut added_groups: Vec<String> = Vec::new();
    for (part_idx, fp_uuid) in part_fps {
        let part = &parts[*part_idx];
        // Match component to its schematic/netlist group (instance path first, then bare symbol
        // UUID via the last path segment. Deliberate difference from 17.4's `GetComponentByUuid`,
        // which returns only the first matching component: Blood matches every copy of a repeated
        // sheet whose symbol UUID equals the bare member UUID).
        let target_gi = part
            .units
            .iter()
            .find_map(|u| by_member_path.get(&normalize_kiid_path(u)).copied())
            .or_else(|| {
                if !part.path.is_empty() {
                    by_member_path.get(&normalize_kiid_path(&part.path)).copied()
                } else {
                    None
                }
            })
            .or_else(|| {
                part.units.iter().find_map(|u| {
                    let norm = normalize_kiid_path(u);
                    norm.rsplit('/')
                        .next()
                        .filter(|s| !s.is_empty())
                        .and_then(|s| by_member_bare.get(&s.to_ascii_lowercase()).copied())
                })
            })
            .or_else(|| {
                let norm = normalize_kiid_path(&part.path);
                norm.rsplit('/')
                    .next()
                    .filter(|s| !s.is_empty())
                    .and_then(|s| by_member_bare.get(&s.to_ascii_lowercase()).copied())
            });

        let new_group_uuid = target_gi.map(|gi| groups[gi].uuid.as_str());
        let existing_idx = find_parent(&board_groups, fp_uuid);
        let existing_uuid = existing_idx.map(|i| board_groups[i].uuid.as_str());

        if new_group_uuid == existing_uuid {
            continue;
        }

        // Remove from existing group.
        if let Some(old_idx) = existing_idx {
            let old_name = board_groups[old_idx].name.clone();
            board_groups[old_idx].members.retain(|m| m != fp_uuid);
            if board_groups[old_idx].members.len() < 2 {
                dissolve_group(&mut board_groups, old_idx);
            }
            out.lines.push(UpdateLine {
                kind: UpdateKind::Change,
                reference: part.reference.clone(),
                value: part.value.clone(),
                footprint: part.footprint.clone(),
                detail: format!("Remove {} from group '{}'", part.reference, old_name),
            });
        }

        // Add to new group.
        if let Some(gi) = target_gi {
            let ng = &groups[gi];
            let target_board_idx = if let Some(&bi) = group_idx_by_uuid.get(&ng.uuid) {
                if board_groups[bi].dissolved {
                    // Re-creating a group dissolved earlier in this run keeps its existing raw/orig
                    // so it commits as exactly one updated group (Point 4b).
                    board_groups[bi].dissolved = false;
                    board_groups[bi].name = ng.name.clone();
                }
                bi
            } else {
                let bi = board_groups.len();
                board_groups.push(BoardGroupState {
                    raw: None,
                    orig: None,
                    orig_was_empty: false,
                    name: ng.name.clone(),
                    uuid: ng.uuid.clone(),
                    lib_id: String::new(),
                    locked: false,
                    members: Vec::new(),
                    dissolved: false,
                });
                group_idx_by_uuid.insert(ng.uuid.clone(), bi);
                added_groups.push(ng.uuid.clone());
                bi
            };

            if !board_groups[target_board_idx].members.iter().any(|m| m == fp_uuid) {
                board_groups[target_board_idx].members.push(fp_uuid.clone());
            }
            out.lines.push(UpdateLine {
                kind: UpdateKind::Change,
                reference: part.reference.clone(),
                value: part.value.clone(),
                footprint: part.footprint.clone(),
                detail: format!("Add {} to group '{}'", part.reference, ng.name),
            });
        }
    }

    // 4a. Pass 1b (Point 1): create missing ancestor parent groups that contain only nested
    //     child groups (no direct footprints), iterating into newly created parents so arbitrary
    //     nesting depths (3+ levels) are created too.
    let mut netlist_parent_by_child: BTreeMap<String, usize> = BTreeMap::new();
    for (pgi, pg) in groups.iter().enumerate() {
        for member_path in &pg.members {
            let resolved = resolve_group_uuid(member_path);
            if netlist_group_by_uuid.contains_key(&resolved) && resolved != pg.uuid {
                netlist_parent_by_child.insert(resolved, pgi);
            } else {
                let bare = member_path.trim_start_matches('/').to_ascii_lowercase();
                if netlist_group_by_uuid.contains_key(&bare) && bare != pg.uuid {
                    netlist_parent_by_child.insert(bare, pgi);
                }
            }
        }
    }
    // Repeat Pass 1b until fixpoint so reviving a dissolved parent at an earlier index also
    // creates its own missing ancestor parent(s).
    loop {
        let mut progress = false;
        let len = board_groups.len();
        for bi in 0..len {
            if board_groups[bi].dissolved {
                continue;
            }
            let child_uuid = board_groups[bi].uuid.clone();
            let Some(&pgi) = netlist_parent_by_child.get(&child_uuid) else {
                continue;
            };
            let png = &groups[pgi];
            if let Some(&existing_pbi) = group_idx_by_uuid.get(&png.uuid) {
                if board_groups[existing_pbi].dissolved {
                    board_groups[existing_pbi].dissolved = false;
                    board_groups[existing_pbi].name = png.name.clone();
                    progress = true;
                }
            } else {
                let pbi = board_groups.len();
                board_groups.push(BoardGroupState {
                    raw: None,
                    orig: None,
                    orig_was_empty: false,
                    name: png.name.clone(),
                    uuid: png.uuid.clone(),
                    lib_id: String::new(),
                    locked: false,
                    members: Vec::new(),
                    dissolved: false,
                });
                group_idx_by_uuid.insert(png.uuid.clone(), pbi);
                added_groups.push(png.uuid.clone());
                progress = true;
            }
        }
        if !progress {
            break;
        }
    }

    // 4b. Pass 2 (`updateGroups`, `board_netlist_updater.cpp:2057-2158`): name, lib_id, nesting.
    let num_groups = board_groups.len();
    for bi in 0..num_groups {
        if board_groups[bi].dissolved {
            continue;
        }
        let buuid = board_groups[bi].uuid.clone();
        let Some(&gi) = netlist_group_by_uuid.get(&buuid) else {
            continue;
        };
        let ng = &groups[gi];

        if board_groups[bi].name != ng.name {
            let old_name = board_groups[bi].name.clone();
            board_groups[bi].name = ng.name.clone();
            out.lines.push(UpdateLine {
                kind: UpdateKind::Change,
                reference: ng.name.clone(),
                value: String::new(),
                footprint: String::new(),
                detail: format!("Change group name from '{}' to '{}'", old_name, ng.name),
            });
        }

        if board_groups[bi].lib_id != ng.lib_id {
            let old_lib = board_groups[bi].lib_id.clone();
            let is_existing = board_groups[bi].raw.is_some();
            board_groups[bi].lib_id = ng.lib_id.clone();
            if is_existing || !ng.lib_id.is_empty() {
                out.lines.push(UpdateLine {
                    kind: UpdateKind::Change,
                    reference: board_groups[bi].name.clone(),
                    value: String::new(),
                    footprint: String::new(),
                    detail: format!("Change group library link from '{}' to '{}'", old_lib, ng.lib_id),
                });
            }
        }

        // Restore nested group parent/child relationships.
        for member_path in &ng.members {
            let resolved = resolve_group_uuid(member_path);
            let child_bi = group_idx_by_uuid.get(&resolved).copied().or_else(|| {
                let bare = member_path.trim_start_matches('/').to_ascii_lowercase();
                group_idx_by_uuid.get(&bare).copied()
            });
            let Some(child_bi) = child_bi else {
                continue;
            };
            if child_bi == bi || board_groups[child_bi].dissolved {
                continue;
            }
            let child_uuid = board_groups[child_bi].uuid.clone();
            if board_groups[bi].members.iter().any(|m| m == &child_uuid) {
                continue;
            }
            // Remove child group from any previous parent group if it moved.
            // Point 4c: do NOT dissolve `prev_parent` below 2 members here (matches 17.4).
            if let Some(prev_parent) = find_parent(&board_groups, &child_uuid) {
                board_groups[prev_parent].members.retain(|m| m != &child_uuid);
            }
            let child_name = board_groups[child_bi].name.clone();
            let parent_name = board_groups[bi].name.clone();
            board_groups[bi].members.push(child_uuid);
            out.lines.push(UpdateLine {
                kind: UpdateKind::Change,
                reference: parent_name.clone(),
                value: String::new(),
                footprint: String::new(),
                detail: format!("Add group '{}' to group '{}'", child_name, parent_name),
            });
        }
    }

    // 4c. Pass 3 (Point 2): detach any child group known to the netlist whose current board
    //     parent is ALSO known to the netlist when the parent's netlist members no longer list it.
    //     User-made board parents (not in `netlist_group_by_uuid`) are left untouched.
    for child_bi in 0..board_groups.len() {
        if board_groups[child_bi].dissolved {
            continue;
        }
        let child_uuid = board_groups[child_bi].uuid.clone();
        if !netlist_group_by_uuid.contains_key(&child_uuid) {
            continue;
        }
        let Some(parent_bi) = find_parent(&board_groups, &child_uuid) else {
            continue;
        };
        let parent_uuid = board_groups[parent_bi].uuid.clone();
        let Some(&parent_gi) = netlist_group_by_uuid.get(&parent_uuid) else {
            continue;
        };
        let parent_still_lists_child = groups[parent_gi].members.iter().any(|m| {
            resolve_group_uuid(m) == child_uuid
                || m.trim_start_matches('/').eq_ignore_ascii_case(&child_uuid)
        });
        if !parent_still_lists_child {
            let child_name = board_groups[child_bi].name.clone();
            let parent_name = board_groups[parent_bi].name.clone();
            board_groups[parent_bi].members.retain(|m| m != &child_uuid);
            out.lines.push(UpdateLine {
                kind: UpdateKind::Change,
                reference: parent_name.clone(),
                value: String::new(),
                footprint: String::new(),
                detail: format!("Remove group '{}' from group '{}'", child_name, parent_name),
            });
        }
    }

    // 5. Point 5: remove footprints deleted by `delete_extra` AFTER `updateGroups`, with NO `< 2`
    //    dissolution rule (matching 17.4's order). Empty groups are swept in step 5b below.
    if !deleted_fp_uuids.is_empty() {
        for gs in &mut board_groups {
            if !gs.dissolved {
                gs.members.retain(|m| !deleted_fp_uuids.contains(m));
            }
        }
    }

    // 5b. Empty-group fixpoint sweep: dissolve every surviving group that this run left without
    //     members (whether emptied by pass 2/3, dissolve_group stripping a child, or step 5
    //     delete_extra) and cascade up to any outer group that becomes empty in turn.
    //     Leave alone a group that was already empty in the file and untouched by this run.
    loop {
        let mut emptied = Vec::new();
        for (i, gs) in board_groups.iter().enumerate() {
            if !gs.dissolved
                && gs.members.is_empty()
                && !(gs.orig_was_empty && !gs.changed_from_orig())
            {
                emptied.push(i);
            }
        }
        if emptied.is_empty() {
            break;
        }
        for i in emptied {
            dissolve_group(&mut board_groups, i);
        }
    }

    // 5. Stage dissolved, modified, and newly created groups into `out.batch`.
    for gs in &board_groups {
        if gs.dissolved {
            if let Some(raw) = gs.raw {
                out.batch.gone.push(raw);
            }
        } else if gs.raw.is_none() {
            out.batch.made.push(out.batch.put.len());
            out.batch.put.push(gs.to_sexpr());
        } else if gs.changed_from_orig() {
            out.batch.put.push(gs.to_sexpr());
        }
    }

    // Retain only added_groups that were not dissolved before commit.
    added_groups.retain(|u| {
        group_idx_by_uuid
            .get(u)
            .is_some_and(|&bi| !board_groups[bi].dissolved)
    });

    Ok(added_groups)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;

    #[test]
    fn kiid_from_name_matches_rfc4122_uuid_v5_and_kicad_174() {
        // Verified against Python uuid.uuid5(UUID("8b8b58e2-3d21-4a24-9dcf-42e0f14001a2"), path)
        // and KiCad 17.4's KIID::FromName (common/kiid.cpp:237).
        assert_eq!(
            kiid_from_name("/22222222-0000-4000-8000-000000000001"),
            "1329b84d-5e7d-5074-9c01-9cb801e34e82"
        );
        assert_eq!(
            kiid_from_name("/bbbbbbbb-0000-4000-8000-000000000001/aaaaaaaa-2222-4000-8000-000000000001"),
            "558bc007-7e5f-5fc4-bdd4-8de8025b9083"
        );
    }

    #[test]
    fn read_netlist_groups_parses_paths_lib_id_and_members() {
        let net = sexpr::parse(
            r#"(export (version "E")
              (groups
                (group
                  (name "ChildG (/Ch1/)")
                  (uuid "/bbbbbbbb-0000-4000-8000-000000000001/aaaaaaaa-2222-4000-8000-000000000001")
                  (lib_id "TestLib:BlkChild")
                  (members
                    (member (uuid "/bbbbbbbb-0000-4000-8000-000000000001/aaaaaaaa-1111-4000-8000-000000000001"))
                    (member (uuid "/bbbbbbbb-0000-4000-8000-000000000001/aaaaaaaa-1111-4000-8000-000000000002"))
                  )
                )
              )
            )"#,
        )
        .unwrap();
        let groups = read_netlist_groups(&net);
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].name, "ChildG (/Ch1/)");
        assert_eq!(groups[0].uuid, kiid_from_name("/bbbbbbbb-0000-4000-8000-000000000001/aaaaaaaa-2222-4000-8000-000000000001"));
        assert_eq!(groups[0].lib_id, "TestLib:BlkChild");
        assert_eq!(groups[0].members.len(), 2);
    }

    #[test]
    fn update_pcb_defaults_transfer_groups_false_and_import_netlist_true() {
        let f8 = crate::editors::schematic_dialogs::UpdatePcbDialogState::default();
        assert!(!f8.options.transfer_groups);
        assert!(f8.options.replace);
        let imp = super::super::update_pcb::import_netlist_default_options();
        assert!(imp.transfer_groups);
        assert!(imp.replace);
        assert!(!imp.delete_extra);
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn real_engine_transfer_groups_update_pcb_and_import_netlist_round_trip_and_undo() {
        use crate::engine::{Document, UpdateOptions};
        let dir = tempfile::tempdir().unwrap();
        let root_u = "00000000-0000-4000-8000-000000000001";
        let r1_s = "11111111-0000-4000-8000-000000000001";
        let r2_s = "11111111-0000-4000-8000-000000000002";
        let r1_f = "33333333-0000-4000-8000-000000000001";
        let r2_f = "33333333-0000-4000-8000-000000000002";
        let g1_s = "22222222-0000-4000-8000-000000000001";
        let g1_b = kiid_from_name(&format!("/{g1_s}"));

        let pcb = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
              (setup (pad_to_mask_clearance 0))
              (net 0 "")
              (footprint "R:R" (layer "F.Cu") (uuid "{r1_f}") (at 40 10)
                (property "Reference" "R1" (at 0 -1.5 0) (layer "F.SilkS") (uuid "33333333-0000-4000-8000-0000000000a1") (effects (font (size 1 1) (thickness 0.15))))
                (property "Value" "1k" (at 0 1.5 0) (layer "F.Fab") (uuid "33333333-0000-4000-8000-0000000000a2") (effects (font (size 1 1) (thickness 0.15))))
                (path "/{r1_s}")
                (pad "1" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net 0 "") (uuid "33333333-0000-4000-8000-0000000000b1"))
                (pad "2" smd rect (at 1 0) (size 0.5 0.5) (layers "F.Cu") (net 0 "") (uuid "33333333-0000-4000-8000-0000000000b2"))
              )
              (footprint "R:R" (layer "F.Cu") (uuid "{r2_f}") (at 50 10)
                (property "Reference" "R2" (at 0 -1.5 0) (layer "F.SilkS") (uuid "33333333-0000-4000-8000-0000000000a3") (effects (font (size 1 1) (thickness 0.15))))
                (property "Value" "1k" (at 0 1.5 0) (layer "F.Fab") (uuid "33333333-0000-4000-8000-0000000000a4") (effects (font (size 1 1) (thickness 0.15))))
                (path "/{r2_s}")
                (pad "1" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net 0 "") (uuid "33333333-0000-4000-8000-0000000000b3"))
                (pad "2" smd rect (at 1 0) (size 0.5 0.5) (layers "F.Cu") (net 0 "") (uuid "33333333-0000-4000-8000-0000000000b4"))
              )
            )"#
        );
        let net_with_group = format!(
            r#"(export (version "E")
              (components
                (comp (ref "R1") (value "1k") (footprint "R:R") (tstamps "/{r1_s}"))
                (comp (ref "R2") (value "1k") (footprint "R:R") (tstamps "/{r2_s}"))
              )
              (groups
                (group (name "NetG") (uuid "/{g1_s}") (lib_id "TestLib:Blk1")
                  (members (member (uuid "/{r1_s}")) (member (uuid "/{r2_s}")))
                )
              )
              (nets (net (code "1") (name "N1") (node (ref "R1") (pin "1")) (node (ref "R2") (pin "1"))))
            )"#
        );
        let pcb_path = dir.path().join("demo.kicad_pcb");
        let net_path = dir.path().join("demo.net");
        std::fs::write(&pcb_path, &pcb).unwrap();
        std::fs::write(&net_path, &net_with_group).unwrap();
        let _ = root_u;

        let mut doc = Document::open(&pcb_path).unwrap();
        let before = doc.text().unwrap();

        // 1. Checkbox OFF: no groups created.
        let plan_off = doc
            .plan_netlist_import(
                &net_path,
                UpdateOptions { replace: true, transfer_groups: false, ..Default::default() },
            )
            .unwrap();
        assert!(plan_off.added_groups.is_empty());
        assert!(!plan_off.lines.iter().any(|l| l.detail.contains("group")));

        // 2. Checkbox ON: group NetG created with deterministic UUID & lib_id.
        let plan_on = doc
            .plan_netlist_import(
                &net_path,
                UpdateOptions { replace: true, transfer_groups: true, ..Default::default() },
            )
            .unwrap();
        assert_eq!(plan_on.added_groups, vec![g1_b.clone()]);
        assert!(plan_on.lines.iter().any(|l| l.detail.contains("Add R1 to group 'NetG'")));
        assert!(plan_on.lines.iter().any(|l| l.detail.contains("TestLib:Blk1")));
        doc.update_board(plan_on).unwrap();
        let after = doc.text().unwrap();
        assert!(after.contains(&format!(r#"(group "NetG""#)));
        assert!(after.contains(&g1_b));
        assert!(after.contains(r#"(lib_id "TestLib:Blk1")"#));

        // 3. Second import without changes produces 0 lines.
        let plan_again = doc
            .plan_netlist_import(
                &net_path,
                UpdateOptions { replace: true, transfer_groups: true, ..Default::default() },
            )
            .unwrap();
        assert!(plan_again.lines.is_empty(), "expected 0 lines, got {:?}", plan_again.lines);

        // 4. Undo restores exact initial board.
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn real_engine_followup_points_1_to_6_nested_detach_props_dissolve_delete_bare() {
        use crate::engine::{Document, UpdateOptions};
        let dir = tempfile::tempdir().unwrap();
        let r1_s = "11111111-0000-4000-8000-000000000001";
        let r2_s = "11111111-0000-4000-8000-000000000002";
        let r3_s = "11111111-0000-4000-8000-000000000003";
        let r4_s = "11111111-0000-4000-8000-000000000004";
        let r1_f = "33333333-0000-4000-8000-000000000001";
        let r2_f = "33333333-0000-4000-8000-000000000002";
        let r3_f = "33333333-0000-4000-8000-000000000003";
        let r4_f = "33333333-0000-4000-8000-000000000004";
        let sh_u = "bbbbbbbb-0000-4000-8000-000000000001";
        let in_a_s = "22222222-0000-4000-8000-000000000001";
        let in_b_s = "22222222-0000-4000-8000-000000000002";
        let out_s = "22222222-0000-4000-8000-000000000003";
        let gp_s = "22222222-0000-4000-8000-000000000004";
        let in_a_b = kiid_from_name(&format!("/{sh_u}/{in_a_s}"));
        let in_b_b = kiid_from_name(&format!("/{sh_u}/{in_b_s}"));
        let out_b = kiid_from_name(&format!("/{sh_u}/{out_s}"));
        let gp_b = kiid_from_name(&format!("/{sh_u}/{gp_s}"));

        let fp = |ref_: &str, fu: &str, p: &str, x: i32| {
            format!(
                r#"(footprint "R:R" (layer "F.Cu") (uuid "{fu}") (at {x} 10)
                  (property "Reference" "{ref_}" (at 0 -1.5 0) (layer "F.SilkS") (uuid "{pfx}a1") (effects (font (size 1 1) (thickness 0.15))))
                  (property "Value" "1k" (at 0 1.5 0) (layer "F.Fab") (uuid "{pfx}a2") (effects (font (size 1 1) (thickness 0.15))))
                  (path "{p}")
                  (pad "1" smd rect (at -1 0) (size 0.5 0.5) (layers "F.Cu") (net 0 "") (uuid "{pfx}b1"))
                  (pad "2" smd rect (at 1 0) (size 0.5 0.5) (layers "F.Cu") (net 0 "") (uuid "{pfx}b2"))
                )"#,
                pfx = &fu[..fu.len() - 2]
            )
        };

        // Point 1: GrandParent -> Outer -> {InnerA, InnerB} with NO direct footprints in GrandParent or Outer.
        let pcb1 = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
              (setup (pad_to_mask_clearance 0)) (net 0 "")
              {} {} {} {}
            )"#,
            fp("R1", r1_f, &format!("/{sh_u}/{r1_s}"), 20),
            fp("R2", r2_f, &format!("/{sh_u}/{r2_s}"), 30),
            fp("R3", r3_f, &format!("/{sh_u}/{r3_s}"), 40),
            fp("R4", r4_f, &format!("/{sh_u}/{r4_s}"), 50),
        );
        let net1 = format!(
            r#"(export (version "E")
              (components
                (comp (ref "R1") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r1_s}"))
                (comp (ref "R2") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r2_s}"))
                (comp (ref "R3") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r3_s}"))
                (comp (ref "R4") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r4_s}"))
              )
              (groups
                (group (name "InnerA") (uuid "/{sh_u}/{in_a_s}") (members (member (uuid "/{sh_u}/{r1_s}")) (member (uuid "/{sh_u}/{r2_s}"))))
                (group (name "InnerB") (uuid "/{sh_u}/{in_b_s}") (members (member (uuid "/{sh_u}/{r3_s}")) (member (uuid "/{sh_u}/{r4_s}"))))
                (group (name "Outer") (uuid "/{sh_u}/{out_s}") (lib_id "TestLib:Outer") (members (member (uuid "/{sh_u}/{in_a_s}")) (member (uuid "/{sh_u}/{in_b_s}"))))
                (group (name "GrandParent") (uuid "/{sh_u}/{gp_s}") (members (member (uuid "/{sh_u}/{out_s}"))))
              )
              (nets (net (code "1") (name "N1") (node (ref "R1") (pin "1"))))
            )"#
        );
        let p1 = dir.path().join("p1.kicad_pcb");
        let n1 = dir.path().join("p1.net");
        std::fs::write(&p1, &pcb1).unwrap();
        std::fs::write(&n1, &net1).unwrap();
        let mut doc = Document::open(&p1).unwrap();
        let plan = doc
            .plan_netlist_import(&n1, UpdateOptions { replace: true, transfer_groups: true, ..Default::default() })
            .unwrap();
        assert!(plan.added_groups.contains(&out_b), "Point 1: Outer must be created and in added_groups");
        assert!(plan.added_groups.contains(&gp_b), "Point 1: GrandParent (3rd level) must be created and in added_groups");
        doc.update_board(plan).unwrap();
        let after1 = doc.text().unwrap();
        assert!(after1.contains(&out_b) && after1.contains("TestLib:Outer"));
        assert!(after1.contains(&gp_b));

        // Point 2: InnerB leaves Outer (placed nowhere).
        let net2 = format!(
            r#"(export (version "E")
              (components
                (comp (ref "R1") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r1_s}"))
                (comp (ref "R2") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r2_s}"))
                (comp (ref "R3") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r3_s}"))
                (comp (ref "R4") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r4_s}"))
              )
              (groups
                (group (name "InnerA") (uuid "/{sh_u}/{in_a_s}") (members (member (uuid "/{sh_u}/{r1_s}")) (member (uuid "/{sh_u}/{r2_s}"))))
                (group (name "InnerB") (uuid "/{sh_u}/{in_b_s}") (members (member (uuid "/{sh_u}/{r3_s}")) (member (uuid "/{sh_u}/{r4_s}"))))
                (group (name "Outer") (uuid "/{sh_u}/{out_s}") (lib_id "TestLib:Outer") (members (member (uuid "/{sh_u}/{in_a_s}"))))
                (group (name "GrandParent") (uuid "/{sh_u}/{gp_s}") (members (member (uuid "/{sh_u}/{out_s}"))))
              )
              (nets (net (code "1") (name "N1") (node (ref "R1") (pin "1"))))
            )"#
        );
        std::fs::write(&n1, &net2).unwrap();
        let plan2 = doc
            .plan_netlist_import(&n1, UpdateOptions { replace: true, transfer_groups: true, ..Default::default() })
            .unwrap();
        assert!(plan2.lines.iter().any(|l| l.detail.contains("Remove group 'InnerB' from group 'Outer'")),
            "Point 2: expected Remove group line, got {:?}", plan2.lines);
        doc.update_board(plan2).unwrap();
        let after2 = crate::editors::sexpr::parse(&doc.text().unwrap()).unwrap();
        let outer_node = after2.all("group").find(|g| word(g, "uuid").eq_ignore_ascii_case(&out_b)).unwrap();
        let outer_members: Vec<String> = outer_node.get("members").unwrap().items().iter().skip(1).map(|c| c.text().to_ascii_lowercase()).collect();
        assert_eq!(outer_members, vec![in_a_b.clone()], "Point 2 & 4c: InnerB removed, Outer stays with 1 member");

        // Point 3 & 6: Custom property preserved on rename + bare sub-sheet UUIDs match.
        let pcb3 = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
              (setup (pad_to_mask_clearance 0)) (net 0 "")
              {} {}
              (group "OldPropG" (uuid "{in_a_b}") (property "Owner" "RFTeam") (members "{r1_f}" "{r2_f}"))
            )"#,
            fp("R1", r1_f, &format!("/{sh_u}/{r1_s}"), 20),
            fp("R2", r2_f, &format!("/{sh_u}/{r2_s}"), 30),
        );
        let net3 = format!(
            r#"(export (version "E")
              (components
                (comp (ref "R1") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r1_s}"))
                (comp (ref "R2") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r2_s}"))
              )
              (groups
                (group (name "NewPropG") (uuid "/{sh_u}/{in_a_s}") (members (member (uuid "{r1_s}")) (member (uuid "{r2_s}"))))
              )
              (nets (net (code "1") (name "N1") (node (ref "R1") (pin "1"))))
            )"#
        );
        let p3 = dir.path().join("p3.kicad_pcb");
        let n3 = dir.path().join("p3.net");
        std::fs::write(&p3, &pcb3).unwrap();
        std::fs::write(&n3, &net3).unwrap();
        let mut doc3 = Document::open(&p3).unwrap();
        let plan3 = doc3
            .plan_netlist_import(&n3, UpdateOptions { replace: true, transfer_groups: true, ..Default::default() })
            .unwrap();
        doc3.update_board(plan3).unwrap();
        let after3 = doc3.text().unwrap();
        assert!(after3.contains("NewPropG"), "Point 3 & 6: renamed with bare sub-sheet UUIDs");
        assert!(after3.contains(r#"(property "Owner" "RFTeam")"#), "Point 3: custom property preserved");

        // Point 4a & 4b:
        // (4a) InnerB dissolves (R3 leaves, leaving <2) -> Outer's members must NOT keep dead InnerB uuid.
        // (4b) InnerA starts with {R1, R2}; R1 leaves (dissolving InnerA), then R3 & R4 join InnerA in
        // the same run -> InnerA must end as EXACTLY ONE group containing {R3, R4}, not duplicated.
        let pcb4 = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
              (setup (pad_to_mask_clearance 0)) (net 0 "")
              {} {} {} {}
              (group "InnerA" (uuid "{in_a_b}") (members "{r1_f}" "{r2_f}"))
              (group "InnerB" (uuid "{in_b_b}") (members "{r3_f}" "{r4_f}"))
              (group "Outer" (uuid "{out_b}") (members "{in_a_b}" "{in_b_b}"))
            )"#,
            fp("R1", r1_f, &format!("/{sh_u}/{r1_s}"), 20),
            fp("R2", r2_f, &format!("/{sh_u}/{r2_s}"), 30),
            fp("R3", r3_f, &format!("/{sh_u}/{r3_s}"), 40),
            fp("R4", r4_f, &format!("/{sh_u}/{r4_s}"), 50),
        );
        let net4 = format!(
            r#"(export (version "E")
              (components
                (comp (ref "R1") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r1_s}"))
                (comp (ref "R2") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r2_s}"))
                (comp (ref "R3") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r3_s}"))
                (comp (ref "R4") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r4_s}"))
              )
              (groups
                (group (name "InnerA") (uuid "/{sh_u}/{in_a_s}") (members (member (uuid "/{sh_u}/{r3_s}")) (member (uuid "/{sh_u}/{r4_s}"))))
                (group (name "Outer") (uuid "/{sh_u}/{out_s}") (members (member (uuid "/{sh_u}/{in_a_s}"))))
              )
              (nets (net (code "1") (name "N1") (node (ref "R1") (pin "1"))))
            )"#
        );
        let p4 = dir.path().join("p4.kicad_pcb");
        let n4 = dir.path().join("p4.net");
        std::fs::write(&p4, &pcb4).unwrap();
        std::fs::write(&n4, &net4).unwrap();
        let mut doc4 = Document::open(&p4).unwrap();
        let plan4 = doc4
            .plan_netlist_import(&n4, UpdateOptions { replace: true, transfer_groups: true, ..Default::default() })
            .unwrap();
        doc4.update_board(plan4).unwrap();
        let after4 = crate::editors::sexpr::parse(&doc4.text().unwrap()).unwrap();
        let inner_a_nodes: Vec<_> = after4.all("group").filter(|g| word(g, "uuid").eq_ignore_ascii_case(&in_a_b)).collect();
        assert_eq!(inner_a_nodes.len(), 1, "Point 4b: dissolved+revived group must appear exactly once");
        let ia_m: BTreeSet<String> = inner_a_nodes[0].get("members").unwrap().items().iter().skip(1).map(|c| c.text().to_ascii_lowercase()).collect();
        assert_eq!(ia_m, BTreeSet::from([r3_f.to_string(), r4_f.to_string()]), "Point 4b: revived group members");
        let out4 = after4.all("group").find(|g| word(g, "uuid").eq_ignore_ascii_case(&out_b)).unwrap();
        let out4_m: Vec<String> = out4.get("members").unwrap().items().iter().skip(1).map(|c| c.text().to_ascii_lowercase()).collect();
        assert!(!out4_m.contains(&in_b_b), "Point 4a: dissolved InnerB must not remain in Outer");

        // Point 5: delete_extra removes deleted footprint after updateGroups with NO <2 dissolution rule.
        let user_g = "55555555-0000-4000-8000-000000000001";
        let t1_u = "44444444-0000-4000-8000-000000000001";
        let pcb5 = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
              (setup (pad_to_mask_clearance 0)) (net 0 "")
              {} {}
              (segment (start 10 10) (end 20 10) (width 0.25) (layer "F.Cu") (net 0) (uuid "{t1_u}"))
              (group "UserG" (uuid "{user_g}") (members "{r2_f}" "{t1_u}"))
            )"#,
            fp("R1", r1_f, &format!("/{sh_u}/{r1_s}"), 20),
            fp("R2", r2_f, &format!("/{sh_u}/{r2_s}"), 30),
        );
        let net5 = format!(
            r#"(export (version "E")
              (components (comp (ref "R1") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r1_s}")))
              (groups)
              (nets (net (code "1") (name "N1") (node (ref "R1") (pin "1"))))
            )"#
        );
        let p5 = dir.path().join("p5.kicad_pcb");
        let n5 = dir.path().join("p5.net");
        std::fs::write(&p5, &pcb5).unwrap();
        std::fs::write(&n5, &net5).unwrap();
        let mut doc5 = Document::open(&p5).unwrap();
        let plan5 = doc5
            .plan_netlist_import(&n5, UpdateOptions { replace: true, delete_extra: true, transfer_groups: true, ..Default::default() })
            .unwrap();
        doc5.update_board(plan5).unwrap();
        let after5 = crate::editors::sexpr::parse(&doc5.text().unwrap()).unwrap();
        let ug = after5.all("group").find(|g| word(g, "uuid").eq_ignore_ascii_case(user_g)).expect("Point 5: UserG with 1 track left must survive delete_extra");
        let ug_m: Vec<String> = ug.get("members").unwrap().items().iter().skip(1).map(|c| c.text().to_ascii_lowercase()).collect();
        assert_eq!(ug_m, vec![t1_u.to_string()]);

        // Empty-group fixpoint sweep + Pass 1b fixpoint on revived earlier parent:
        // (a) Delete footprints empties Inner{R2, R3}, which cascades to empty Outer{Inner} -> both gone,
        //     while a pre-existing untouched empty group `PreEmpty` stays untouched.
        let pre_empty_g = "55555555-0000-4000-8000-000000000099";
        let pcb6 = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
              (setup (pad_to_mask_clearance 0)) (net 0 "")
              {} {} {}
              (group "Inner" (uuid "{in_b_b}") (members "{r2_f}" "{r3_f}"))
              (group "Outer" (uuid "{out_b}") (members "{in_b_b}"))
              (group "PreEmpty" (uuid "{pre_empty_g}") (members))
            )"#,
            fp("R1", r1_f, &format!("/{sh_u}/{r1_s}"), 20),
            fp("R2", r2_f, &format!("/{sh_u}/{r2_s}"), 30),
            fp("R3", r3_f, &format!("/{sh_u}/{r3_s}"), 40),
        );
        let p6 = dir.path().join("p6.kicad_pcb");
        std::fs::write(&p6, &pcb6).unwrap();
        let mut doc6 = Document::open(&p6).unwrap();
        let plan6 = doc6
            .plan_netlist_import(&n5, UpdateOptions { replace: true, delete_extra: true, transfer_groups: true, ..Default::default() })
            .unwrap();
        doc6.update_board(plan6).unwrap();
        let after6 = crate::editors::sexpr::parse(&doc6.text().unwrap()).unwrap();
        assert!(after6.all("group").all(|g| !word(g, "uuid").eq_ignore_ascii_case(&in_b_b)), "emptied Inner must be dissolved");
        assert!(after6.all("group").all(|g| !word(g, "uuid").eq_ignore_ascii_case(&out_b)), "cascaded empty Outer must be dissolved");
        assert!(after6.all("group").any(|g| word(g, "uuid").eq_ignore_ascii_case(pre_empty_g)), "untouched pre-existing empty group stays");

        // (b) Pass 1b fixpoint: Outer is at index 0, starts with {R1, R2}, dissolved in Pass 1 when R1 leaves;
        //     InnerA is at index 1; Pass 1b revives Outer (at earlier index 0) as parent of InnerA,
        //     and the fixpoint pass must then create GrandParent as parent of revived Outer!
        let pcb7 = format!(
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (5 "F.SilkS" user) (9 "F.Fab" user))
              (setup (pad_to_mask_clearance 0)) (net 0 "")
              {} {} {} {}
              (group "Outer" (uuid "{out_b}") (members "{r1_f}" "{r2_f}"))
              (group "InnerA" (uuid "{in_a_b}") (members "{r3_f}" "{r4_f}"))
            )"#,
            fp("R1", r1_f, &format!("/{sh_u}/{r1_s}"), 20),
            fp("R2", r2_f, &format!("/{sh_u}/{r2_s}"), 30),
            fp("R3", r3_f, &format!("/{sh_u}/{r3_s}"), 40),
            fp("R4", r4_f, &format!("/{sh_u}/{r4_s}"), 50),
        );
        let net7 = format!(
            r#"(export (version "E")
              (components
                (comp (ref "R1") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r1_s}"))
                (comp (ref "R2") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r2_s}"))
                (comp (ref "R3") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r3_s}"))
                (comp (ref "R4") (value "1k") (footprint "R:R") (tstamps "/{sh_u}/{r4_s}"))
              )
              (groups
                (group (name "InnerA") (uuid "/{sh_u}/{in_a_s}") (members (member (uuid "/{sh_u}/{r3_s}")) (member (uuid "/{sh_u}/{r4_s}"))))
                (group (name "Outer") (uuid "/{sh_u}/{out_s}") (members (member (uuid "/{sh_u}/{in_a_s}"))))
                (group (name "GrandParent") (uuid "/{sh_u}/{gp_s}") (members (member (uuid "/{sh_u}/{out_s}"))))
              )
              (nets (net (code "1") (name "N1") (node (ref "R1") (pin "1"))))
            )"#
        );
        let p7 = dir.path().join("p7.kicad_pcb");
        let n7 = dir.path().join("p7.net");
        std::fs::write(&p7, &pcb7).unwrap();
        std::fs::write(&n7, &net7).unwrap();
        let mut doc7 = Document::open(&p7).unwrap();
        let plan7 = doc7
            .plan_netlist_import(&n7, UpdateOptions { replace: true, transfer_groups: true, ..Default::default() })
            .unwrap();
        assert!(plan7.added_groups.contains(&gp_b), "Pass 1b fixpoint must create GrandParent above revived earlier Outer");
        doc7.update_board(plan7).unwrap();
        let after7 = crate::editors::sexpr::parse(&doc7.text().unwrap()).unwrap();
        assert!(after7.all("group").any(|g| word(g, "uuid").eq_ignore_ascii_case(&gp_b)));
    }
}
