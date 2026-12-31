//! KiCad's Append Board: everything on another board as a clip that the pointer carries. The open board gets the
//! layers it lacks in the same step as the items. Its own settings stay.
use super::*;
use crate::editors::board_setup::grown;

#[path = "append_layers.rs"]
pub(super) mod append_layers;
pub use append_layers::{
    LayerLoss, LayerMapRow, LayerPlan, count_layer_losses, count_remap_effects, duplicate_targets,
    leftover_mapped_layers, plan_layers,
};

/// In a clip: this is a whole board, and the layers it has come along.
pub(super) const NOTE: &str = "appended_board";
/// In a clip: apply incoming custom layer aliases onto existing destination layers.
pub(super) const TAKE_NAMES_NOTE: &str = "appended_take_layer_names";
/// In a clip: custom undo label for the paste commit (e.g. `"Place Design Block"`).
pub(super) const UNDO_LABEL_NOTE: &str = "appended_undo_label";
/// In a clip: pre-renew UUID of the newly created outer group to select after placement.
pub(super) const SELECT_GROUP_NOTE: &str = "appended_select_group";

/// Options for wrapping and labelling an appended board or board design block.
#[derive(Clone, Debug)]
pub struct AppendBoardOptions {
    pub place_as_group: bool,
    pub design_block_lib_id: Option<String>,
    pub undo_label: Option<String>,
    pub select_group: bool,
}

impl AppendBoardOptions {
    /// Default options for plain Append Board (KiCad 17.4 default `place_as_group = true`,
    /// undo label `"Append Board"`, selects the created group).
    pub fn plain() -> Self {
        Self::plain_with_group(true)
    }

    /// Options for plain Append Board with explicit `place_as_group` setting.
    pub fn plain_with_group(place_as_group: bool) -> Self {
        Self {
            place_as_group,
            design_block_lib_id: None,
            undo_label: Some("Append Board".into()),
            select_group: place_as_group,
        }
    }

    /// Options for placing a board design block (`pcbnew.InteractiveDrawing.placeDesignBlock`).
    pub fn design_block(lib_id: String, place_as_group: bool) -> Self {
        Self {
            place_as_group,
            design_block_lib_id: Some(lib_id),
            undo_label: Some("Place Design Block".into()),
            select_group: place_as_group,
        }
    }
}

/// Shared grouping helper for board design block placement and Append Board, matching KiCad 17.4
/// `PCB_CONTROL::AppendBoard` (`pcb_control.cpp:2361-2425`):
/// - Counts only top-level items (not inside an inner group/generator, and not constraints).
/// - Creates an outer `(group ...)` only when `opts.place_as_group` is true and there are >= 2
///   top-level items.
/// - Propagates `(locked yes)` if any top-level item is locked.
/// - Attaches `(lib_id ...)` when `opts.design_block_lib_id` is `Some`.
/// Returns `(origin, created_group_uuid)`.
pub(super) fn wrap_appended_board_group(
    items: &mut Vec<Sexpr>,
    name: &str,
    opts: &AppendBoardOptions,
) -> (XY, Option<String>) {
    let grouped: HashSet<String> = items
        .iter()
        .filter(|n| matches!(n.key(), "group" | "generated"))
        .filter_map(|n| n.get("members"))
        .flat_map(|m| (1..m.items().len()).map(|i| m.arg(i - 1).to_lowercase()))
        .collect();
    let uuid = |n: &Sexpr| n.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
    let alone = |n: &&Sexpr| n.key() != "constraint" && !grouped.contains(&uuid(n).to_lowercase());
    let leftmost = |at: XY, p: XY| if (p[0], p[1]) < (at[0], at[1]) { p } else { at };
    let from = items
        .iter()
        .filter(alone)
        .filter_map(arrange::position)
        .reduce(leftmost)
        .or_else(|| items.iter().filter_map(arrange::position).reduce(leftmost))
        .unwrap_or_default();
    let outer: Vec<&Sexpr> = items.iter().filter(alone).collect();
    let created_group = if opts.place_as_group && outer.len() >= 2 {
        let locked = outer
            .iter()
            .any(|n| n.flag("locked"))
            .then(|| list("locked", [atom("yes")]));
        let lib_id = opts
            .design_block_lib_id
            .as_deref()
            .map(|id| list("lib_id", [quote(id)]));
        let g_uuid = placement::fresh();
        let g_uuid_str = g_uuid.arg(0);
        let members = list("members", outer.iter().map(|n| quote(&uuid(n))));
        items.push(list(
            "group",
            [quote(name), g_uuid]
                .into_iter()
                .chain(locked)
                .chain(lib_id)
                .chain([members]),
        ));
        Some(g_uuid_str)
    } else {
        None
    };
    (from, created_group)
}
/// KiCad 6, the first that writes boards as this program reads them.
const READ_SINCE: f64 = 20211014.;
/// The first format with geometric constraints.
pub(crate) const CONSTRAINED_SINCE: i64 = 20260624;

/// A board to be put down on another one.
#[derive(Debug)]
pub struct Appended {
    pub clip: String,
    /// The copper layers of the open board, now and with this one on it.
    pub copper: (usize, usize),
    /// Non-copper layers added from the appended board.
    pub layers_added: Vec<String>,
    /// Layers whose custom name in the appended board differed or collided (`(layer, their_alias)`).
    pub layers_renamed: Vec<(String, String)>,
    /// Whether the open board has a `.kicad_pro` project file.
    pub has_project: bool,
    /// Incoming board text variables missing from the open board's project (or all of them without a project).
    pub missing_text_vars: Vec<String>,
    /// Text variables present in both the project and the appended board with different values (`(key, here, there)`).
    pub text_vars_kept: Vec<(String, String, String)>,
    /// Embedded files present in both boards whose content differs (the open board's file stays).
    pub files_kept: Vec<String>,
    /// Nets whose open-board net chain stays when the appended board puts them in a different chain (`(net, here, there)`).
    pub chains_kept: Vec<(String, String, String)>,
    /// Net chains with the same name on both boards whose members were joined.
    pub chains_joined: Vec<String>,
    /// Board variants whose open-board name/description stayed when the appended board had a case-insensitive match (`(here_name, there_detail)`).
    pub variants_kept: Vec<(String, String)>,
    /// Board variants present on both boards with matching name and description (their footprints are joined under the same variant).
    pub variants_joined: Vec<String>,
    /// Automatic layer mapping plan between the incoming and open boards.
    pub layer_plan: LayerPlan,
    /// Items left out (or vias widened) by layers omitted in the mapping.
    pub layers_omitted: Vec<LayerLoss>,
    /// Non-omit remap effects (e.g. track losing mask opening when mapped to inner/opposite copper, collapsed backdrill, dropped footprint stackup).
    pub remap_notes: Vec<String>,
    /// Destination layers that receive two or more incoming layers (may short nets).
    pub duplicate_targets: Vec<(String, Vec<String>)>,
    /// Board-level features present in the appended file that are not carried over yet.
    pub omitted: Vec<String>,
}

/// Extract `(name, description)` from a board-level `(variant (name "...") (description "..."))`.
fn parse_variant(n: &Sexpr) -> Option<(String, String)> {
    let name = n.get("name").map(|c| c.arg(0)).unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let desc = n.get("description").map(|c| c.arg(0)).unwrap_or_default();
    Some((name, desc))
}

/// Format `(name, description)` into a KiCad 17.4 `(variant ...)` expression.
fn format_variant(name: &str, desc: &str) -> Sexpr {
    list("variant", [list("name", [quote(name)]), list("description", [quote(desc)])])
}

/// Collect all incoming variant declarations (board-level `(variants ...)` plus any variant names
/// referenced on incoming footprints that were not declared at board level), skipping KiCad's
/// reserved default variant name (`"< Default >"`).
fn incoming_variants(board_variants: &[Sexpr], items: &[Sexpr]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = vec![];
    let mut push = |name: String, desc: String| {
        if !is_default_variant_name(&name)
            && !out.iter().any(|(n, _)| same_variant_name(n, &name))
        {
            out.push((name, desc));
        }
    };
    for v in board_variants.iter().filter_map(parse_variant) {
        push(v.0, v.1);
    }
    for fp in items.iter().filter(|n| n.key() == "footprint") {
        for v in fp.all("variant") {
            let name = v.get("name").map(|c| c.arg(0)).unwrap_or_default();
            push(name, String::new());
        }
    }
    out
}

/// Extract `(chain_name, member_nets, terminal_pads)` from a `(net_chain ...)` expression.
fn parse_chain(n: &Sexpr) -> Option<(String, Vec<String>, Vec<String>)> {
    let name = n.get("name").map(|c| c.arg(0)).unwrap_or_default();
    let mut nets = vec![];
    if let Some(members) = n.get("members") {
        for c in members.items().iter().skip(1) {
            let net = match c.key() {
                "net" => c.arg(0),
                "member" => c.get("net").map(|m| m.arg(0)).unwrap_or_default(),
                _ => String::new(),
            };
            if !net.is_empty() && !nets.contains(&net) {
                nets.push(net);
            }
        }
    }
    let pads: Vec<String> = n
        .all("terminal_pad")
        .map(|p| p.arg(0))
        .filter(|p| !p.is_empty())
        .take(2)
        .collect();
    if name.is_empty() && nets.is_empty() { None } else { Some((name, nets, pads)) }
}

/// Format `(name, nets, pads)` back into a KiCad 17.4 `(net_chain ...)` expression.
fn format_chain(name: &str, nets: &[String], pads: &[String]) -> Sexpr {
    let members = list("members", nets.iter().map(|n| list("net", [quote(n)])));
    let pad_nodes = pads.iter().take(2).map(|p| list("terminal_pad", [quote(p)]));
    list("net_chain", [list("name", [quote(name)]), members].into_iter().chain(pad_nodes))
}

/// KiCad's standard display name for a layer when it differs from the canonical internal name
/// (`common/layer_id.cpp`). Treating this as equivalent to no alias avoids false rename notices.
fn standard_layer_name(layer: &str) -> Option<&'static str> {
    match layer {
        "B.Adhes" => Some("B.Adhesive"),
        "F.Adhes" => Some("F.Adhesive"),
        "B.SilkS" => Some("B.Silkscreen"),
        "F.SilkS" => Some("F.Silkscreen"),
        "Dwgs.User" => Some("User.Drawings"),
        "Cmts.User" => Some("User.Comments"),
        "Eco1.User" => Some("User.Eco1"),
        "Eco2.User" => Some("User.Eco2"),
        "F.CrtYd" => Some("F.Courtyard"),
        "B.CrtYd" => Some("B.Courtyard"),
        _ => None,
    }
}

/// Detect board-level sections or unhandled root entries in `text` that Append Board does not carry over.
fn omitted_sections(text: &str) -> Vec<String> {
    let Ok(root) = sexpr::parse(text) else { return vec![] };
    let mut out: Vec<String> = vec![];
    let mut push = |label: String| {
        if !out.contains(&label) {
            out.push(label);
        }
    };
    for n in root.items().iter().skip(1) {
        match n.key() {
            // Header/metadata or destination-owned sections that KiCad 17.4 also keeps from the open board.
            "version" | "host" | "generator" | "generator_version" | "general" | "paper" | "page"
            | "title_block" | "layers" | "setup" | "net" | NOTE | TAKE_NAMES_NOTE => {}
            // Carried over by Append Board.
            "property" if n.items().len() == 3 => {}
            "embedded_files" | "embedded_fonts" | "net_chains" | "variants" => {}
            // Teardrop zones are regenerated on the destination board (same as KiCad).
            "zone" if n.at(&["attr", "teardrop"]).is_some() => {}
            // Known omitted board-level sections.
            "net_class" => push("legacy net classes".into()),
            // Board items with identity come along via Clip::parse.
            _ if board_edits::identity(n).is_some() => {}
            // Catch-all: anything else at the root that Clip::parse would drop through `_ => {}`.
            other if !other.is_empty() => push(other.to_owned()),
            _ => {}
        }
    }
    out
}

/// Non-copper layers added from `theirs`, and layers whose custom alias differed or was dropped.
fn layer_changes(own: &Sexpr, theirs: &Sexpr, merged: &Sexpr) -> (Vec<String>, Vec<(String, String)>) {
    let alias = |n: &Sexpr| {
        let name = n.arg(0);
        let a = n.arg(2);
        if a.is_empty() || a == "hide" || a == name || Some(a.as_str()) == standard_layer_name(&name) {
            String::new()
        } else {
            a
        }
    };
    let own_map: HashMap<String, String> = own.items().iter().skip(1).map(|n| (n.arg(0), alias(n))).collect();
    let merged_map: HashMap<String, String> = merged.items().iter().skip(1).map(|n| (n.arg(0), alias(n))).collect();
    let mut added = vec![];
    let mut renamed = vec![];
    for n in theirs.items().iter().skip(1) {
        let name = n.arg(0);
        let their_alias = alias(n);
        if !own_map.contains_key(&name) {
            if !name.ends_with(".Cu") {
                added.push(name.clone());
            }
            if !their_alias.is_empty() && merged_map.get(&name).map(String::as_str) != Some(their_alias.as_str()) {
                renamed.push((name, their_alias));
            }
        } else if !their_alias.is_empty() && own_map.get(&name).map(String::as_str) != Some(their_alias.as_str()) {
            renamed.push((name, their_alias));
        }
    }
    (added, renamed)
}

/// The board in `text`, called `name`, to go on one with these `layers`. As in KiCad it hangs on the item farthest to
/// the left, and all of it is a group with the name of the file.
pub fn appended(text: &str, name: &str, layers: &Sexpr) -> R<Appended> {
    appended_for(text, name, layers, None, None, None, None)
}

/// Inspect an incoming board's layers against the open board's `layers` to decide whether the
/// Map Layers form should open (and populate its default 17.4 auto-match).
pub fn plan_append_layers(text: &str, name: &str, layers: &Sexpr) -> R<LayerPlan> {
    if !text.trim_start().starts_with("(kicad_pcb") {
        return Err(format!("{name} is not a KiCad board"));
    }
    let clip = Clip::parse(text).map_err(|_| format!("There is nothing on {name} that can be appended"))?;
    if !clip.version.as_ref().and_then(|v| v.num(0)).is_some_and(|v| v >= READ_SINCE) {
        return Err(format!("{name} is from before KiCad 6. Open it and use Upgrade File Format first"));
    }
    let theirs = clip.layers.ok_or_else(|| format!("{name} has no layers"))?;
    Ok(plan_layers(layers, &theirs))
}

/// Parse the incoming board's items once so `AppendLayersForm` can compute live loss counts
/// without re-parsing the file on every change.
pub fn parse_append_items(text: &str) -> Vec<Sexpr> {
    Clip::parse(text).map(|c| c.items).unwrap_or_default()
}

/// Preview exact item losses for any layers currently set to `None` (left out) in `rows`.
pub fn preview_layer_losses(text: &str, rows: &[LayerMapRow]) -> Vec<LayerLoss> {
    count_layer_losses(&parse_append_items(text), rows)
}

/// Like [`appended`], with the open board's project `text_variables` (when a `.kicad_pro` exists)
/// and existing `(embedded_files ...)` / `(net_chains ...)` / `(variants ...)` sections for pre-commit notices.
/// Uses KiCad 17.4's automatic layer match without opening a dialog (also used by automation).
pub fn appended_for(
    text: &str,
    name: &str,
    layers: &Sexpr,
    project_vars: Option<&HashMap<String, String>>,
    own_files: Option<&Sexpr>,
    own_chains: Option<&Sexpr>,
    own_variants: Option<&Sexpr>,
) -> R<Appended> {
    appended_with_layers(text, name, layers, project_vars, own_files, own_chains, own_variants, None)
}

/// Like [`appended_for`], applying an explicit `(rows, keep_own_names)` layer mapping from the Map Layers form.
#[allow(clippy::too_many_arguments)]
pub fn appended_with_layers(
    text: &str,
    name: &str,
    layers: &Sexpr,
    project_vars: Option<&HashMap<String, String>>,
    own_files: Option<&Sexpr>,
    own_chains: Option<&Sexpr>,
    own_variants: Option<&Sexpr>,
    mapping: Option<(&[LayerMapRow], bool)>,
) -> R<Appended> {
    appended_with_options(
        text,
        name,
        layers,
        project_vars,
        own_files,
        own_chains,
        own_variants,
        mapping,
        &AppendBoardOptions::plain(),
    )
}

/// Full board-append preparation supporting both plain Append Board and Board Design Block placement.
#[allow(clippy::too_many_arguments)]
pub fn appended_with_options(
    text: &str,
    name: &str,
    layers: &Sexpr,
    project_vars: Option<&HashMap<String, String>>,
    own_files: Option<&Sexpr>,
    own_chains: Option<&Sexpr>,
    own_variants: Option<&Sexpr>,
    mapping: Option<(&[LayerMapRow], bool)>,
    opts: &AppendBoardOptions,
) -> R<Appended> {
    if !text.trim_start().starts_with("(kicad_pcb") {
        return Err(format!("{name} is not a KiCad board"));
    }
    let omitted = omitted_sections(text);
    let mut clip = Clip::parse(text).map_err(|_| format!("There is nothing on {name} that can be appended"))?;
    if !clip.version.as_ref().and_then(|v| v.num(0)).is_some_and(|v| v >= READ_SINCE) {
        return Err(format!("{name} is from before KiCad 6. Open it and use Upgrade File Format first"));
    }
    let orig_theirs = clip.layers.clone().ok_or_else(|| format!("{name} has no layers"))?;
    let layer_plan = plan_layers(layers, &orig_theirs);
    let (active_rows, keep_own_names) = match mapping {
        Some((rows, keep)) => (rows, keep),
        None => (layer_plan.rows.as_slice(), layer_plan.keep_own_names),
    };
    let layers_omitted = count_layer_losses(&clip.items, active_rows);
    let remap_notes = count_remap_effects(&clip.items, active_rows);
    let dup_targets = duplicate_targets(active_rows);
    append_layers::apply_layer_map(&mut clip, active_rows, keep_own_names);
    if clip.items.is_empty() {
        return Err(format!("Nothing on {name} is left to append with those layers left out"));
    }
    let theirs = clip.layers.clone().ok_or_else(|| format!("{name} has no layers"))?;
    let blank = || list("setup", []);
    let all = grown::grown_with_names([blank(), layers.clone(), blank()], &theirs, !keep_own_names)?
        .map_or_else(|| layers.clone(), |[_, all, _]| all);
    let (layers_added, layers_renamed) = if keep_own_names {
        layer_changes(layers, &theirs, &all)
    } else {
        (layer_changes(layers, &theirs, &all).0, vec![])
    };
    let has_project = project_vars.is_some();
    let mut missing_text_vars = vec![];
    let mut text_vars_kept = vec![];
    for (k, v) in &clip.properties {
        match project_vars.and_then(|pvars| pvars.get(k)) {
            Some(here) if here != v => {
                if !text_vars_kept.iter().any(|(ek, _, _)| ek == k) {
                    text_vars_kept.push((k.clone(), here.clone(), v.clone()));
                }
            }
            Some(_) => {}
            None => {
                if !missing_text_vars.contains(k) {
                    missing_text_vars.push(k.clone());
                }
            }
        }
    }
    let mut files_kept = vec![];
    if let Some(own) = own_files {
        let sig = |f: &Sexpr| -> (String, String, String) {
            (
                f.get("type").map(|t| t.arg(0)).unwrap_or_default(),
                f.get("checksum").map(|c| c.arg(0)).unwrap_or_default(),
                f.get("data").map(|d| d.compact()).unwrap_or_default(),
            )
        };
        let own_map: HashMap<String, (String, String, String)> = own
            .all("file")
            .filter_map(|f| {
                let n = f.get("name")?.arg(0);
                (!n.is_empty()).then(|| (n, sig(f)))
            })
            .collect();
        for f in &clip.embedded_files {
            if let Some(fname) = f.get("name").map(|n| n.arg(0)).filter(|n| !n.is_empty())
                && let Some(own_sig) = own_map.get(&fname)
                && *own_sig != sig(f)
                && !files_kept.contains(&fname)
            {
                files_kept.push(fname);
            }
        }
    }
    let mut chains_kept = vec![];
    let mut chains_joined = vec![];
    if let Some(own) = own_chains {
        let mut own_net_chain: HashMap<String, String> = HashMap::new();
        let mut own_chain_names: HashSet<String> = HashSet::new();
        for c in own.all("net_chain").filter_map(parse_chain) {
            own_chain_names.insert(c.0.clone());
            for net in c.1 {
                own_net_chain.entry(net).or_insert_with(|| c.0.clone());
            }
        }
        for (cname, nets, _) in clip.net_chains.iter().filter_map(parse_chain) {
            let mut joined_any = false;
            for net in nets {
                match own_net_chain.get(&net) {
                    Some(here) if *here != cname => {
                        if !chains_kept.iter().any(|(n, _, _)| n == &net) {
                            chains_kept.push((net, here.clone(), cname.clone()));
                        }
                    }
                    Some(_) => {}
                    None => {
                        if own_chain_names.contains(&cname) {
                            joined_any = true;
                        }
                    }
                }
            }
            if joined_any && !chains_joined.contains(&cname) {
                chains_joined.push(cname);
            }
        }
    }
    let mut variants_kept = vec![];
    let mut variants_joined = vec![];
    if let Some(own) = own_variants {
        let own_list: Vec<(String, String)> = own.all("variant").filter_map(parse_variant).collect();
        for (vname, vdesc) in incoming_variants(&clip.variants, &clip.items) {
            if let Some((here_name, here_desc)) = own_list.iter().find(|(n, _)| same_variant_name(n, &vname)) {
                let name_differs = *here_name != vname;
                let desc_differs = !vdesc.is_empty() && *here_desc != vdesc;
                if name_differs || desc_differs {
                    if !variants_kept.iter().any(|(n, _)| n == here_name) {
                        let detail = match (name_differs, desc_differs) {
                            (true, true) => format!("{vname} / {vdesc}"),
                            (true, false) => vname,
                            (false, true) => vdesc,
                            (false, false) => unreachable!(),
                        };
                        variants_kept.push((here_name.clone(), detail));
                    }
                } else if !variants_joined.contains(here_name) {
                    variants_joined.push(here_name.clone());
                }
            }
        }
    }
    let mut items = clip.items;
    let (from, created_group) = wrap_appended_board_group(&mut items, name, opts);
    items.iter_mut().for_each(|n| board_edits::shift(n, [-from[0], -from[1]]));
    let embedded_fonts = clip.embedded_fonts.then(|| list("embedded_fonts", [atom("yes")]));
    let embedded_files = (!clip.embedded_files.is_empty()).then(|| list("embedded_files", clip.embedded_files));
    let net_chains = (!clip.net_chains.is_empty()).then(|| list("net_chains", clip.net_chains));
    let variants = (!clip.variants.is_empty()).then(|| list("variants", clip.variants));
    let take_names = (!keep_own_names).then(|| list(TAKE_NAMES_NOTE, [atom("yes")]));
    let undo_label = opts.undo_label.as_deref().map(|l| list(UNDO_LABEL_NOTE, [quote(l)]));
    let select_group = created_group
        .filter(|_| opts.select_group)
        .map(|u| list(SELECT_GROUP_NOTE, [quote(&u)]));
    let head = [clip.version.expect("looked at before"), list("generator", [quote("kicad-blood")]), list(NOTE, [atom("yes")]), all.clone()];
    let clip = list(
        "kicad_pcb",
        head.into_iter()
            .chain(take_names)
            .chain(undo_label)
            .chain(select_group)
            .chain(embedded_fonts)
            .chain(embedded_files)
            .chain(net_chains)
            .chain(variants)
            .chain(items),
    )
    .to_file();
    Ok(Appended { clip, copper: (grown::copper_in(layers), grown::copper_in(&all)), layers_added, layers_renamed, has_project, missing_text_vars, text_vars_kept, files_kept, chains_kept, chains_joined, variants_kept, variants_joined, layer_plan, layers_omitted, remap_notes, duplicate_targets: dup_targets, omitted })
}

/// Whether a board of this version can take in another one. Older ones number their nets.
pub fn fits_on(version: i64) -> R<()> {
    if version < fill::NAMED_NETS_SINCE {
        return Err("This board is in an older format. Use Upgrade File Format before you append another one".into());
    }
    Ok(())
}

impl Doc {
    /// The sections that change for such a clip.
    pub(super) fn grown_for(&self, clip: &Clip) -> R<Vec<Sexpr>> {
        let Some(theirs) = clip.layers.as_ref().filter(|_| clip.appended) else { return Ok(vec![]) };
        let version = self.file_version()?;
        fits_on(version)?;
        if version < CONSTRAINED_SINCE && clip.items.iter().any(|n| n.key() == "constraint") {
            return Err("That board has geometric constraints, which this board's older format cannot hold. Use Upgrade File Format on this board first".into());
        }
        let own = [self.section("general")?, self.section("layers")?, self.section("setup")?];
        let mut out: Vec<Sexpr> = grown::grown_with_names(own.clone(), theirs, clip.take_layer_names)?
            .map(|new| new.into_iter().zip(own).filter(|(new, own)| new != own).map(|(new, _)| new).collect())
            .unwrap_or_default();
        if clip.embedded_fonts {
            let already = self.section("embedded_fonts").ok().is_some_and(|s| s.arg(0) == "yes");
            if !already {
                out.push(list("embedded_fonts", [atom("yes")]));
            }
        }
        if !clip.embedded_files.is_empty() {
            let mut merged: Vec<Sexpr> = self
                .section("embedded_files")
                .ok()
                .map(|s| s.all("file").cloned().collect())
                .unwrap_or_default();
            let mut existing: HashSet<String> = merged
                .iter()
                .filter_map(|f| f.get("name").map(|n| n.arg(0)))
                .collect();
            let before_len = merged.len();
            for file in &clip.embedded_files {
                if let Some(name) = file.get("name").map(|n| n.arg(0)).filter(|n| !n.is_empty())
                    && existing.insert(name)
                {
                    merged.push(file.clone());
                }
            }
            if merged.len() > before_len {
                out.push(list("embedded_files", merged));
            }
        }
        if !clip.net_chains.is_empty() {
            // Map each appended pad UUID -> its net name so we only accept a terminal_pad whose net
            // belongs to the chain that receives it.
            let mut pad_net: HashMap<String, String> = HashMap::new();
            for fp in clip.items.iter().filter(|n| n.key() == "footprint") {
                for pad in fp.all("pad") {
                    if let Some(u) = pad.get("uuid").map(|u| u.arg(0).to_lowercase())
                        && let Some(net) = pad.get("net").map(|n| n.arg(0)).filter(|n| !n.is_empty())
                    {
                        pad_net.insert(u, net);
                    }
                }
            }
            let pad_fits = |pad_uuid: &str, members: &[String]| -> bool {
                pad_net
                    .get(&pad_uuid.to_lowercase())
                    .is_some_and(|net| members.iter().any(|m| m == net))
            };
            let mut chains: Vec<(String, Vec<String>, Vec<String>)> = self
                .section("net_chains")
                .ok()
                .map(|s| s.all("net_chain").filter_map(parse_chain).collect())
                .unwrap_or_default();
            let mut net_owner: HashMap<String, String> = HashMap::new();
            for (cname, nets, _) in &chains {
                for net in nets {
                    net_owner.entry(net.clone()).or_insert_with(|| cname.clone());
                }
            }
            let mut changed = false;
            for (cname, inc_nets, inc_pads) in clip.net_chains.iter().filter_map(parse_chain) {
                let kept_nets: Vec<String> = inc_nets
                    .into_iter()
                    .filter(|net| match net_owner.get(net) {
                        Some(owner) => owner == &cname,
                        None => true,
                    })
                    .collect();
                if kept_nets.is_empty() {
                    continue;
                }
                if let Some(pos) = chains.iter().position(|(n, _, _)| n == &cname) {
                    for net in kept_nets {
                        if !chains[pos].1.contains(&net) {
                            chains[pos].1.push(net.clone());
                            net_owner.insert(net, cname.clone());
                            changed = true;
                        }
                    }
                    let members = chains[pos].1.clone();
                    for pad in inc_pads {
                        if chains[pos].2.len() < 2
                            && !chains[pos].2.contains(&pad)
                            && pad_fits(&pad, &members)
                        {
                            chains[pos].2.push(pad);
                            changed = true;
                        }
                    }
                } else {
                    let kept_pads: Vec<String> = inc_pads
                        .into_iter()
                        .filter(|pad| pad_fits(pad, &kept_nets))
                        .take(2)
                        .collect();
                    for net in &kept_nets {
                        net_owner.insert(net.clone(), cname.clone());
                    }
                    chains.push((cname, kept_nets, kept_pads));
                    changed = true;
                }
            }
            if changed {
                if self.file_version()? < 20260512 {
                    return Err(
                        "Net chains cannot be added to a board of an older format. Use Upgrade File Format first"
                            .into(),
                    );
                }
                let nodes: Vec<Sexpr> = chains.iter().map(|(n, nets, pads)| format_chain(n, nets, pads)).collect();
                out.push(list("net_chains", nodes));
            }
        }
        let inc_vars = incoming_variants(&clip.variants, &clip.items);
        if !inc_vars.is_empty() {
            if self.file_version()? < 20260101 {
                return Err(
                    "Design variants cannot be added to a board of an older format. Use Upgrade File Format first"
                        .into(),
                );
            }
            let mut merged: Vec<(String, String)> = self
                .section("variants")
                .ok()
                .map(|s| s.all("variant").filter_map(parse_variant).collect())
                .unwrap_or_default();
            let before_len = merged.len();
            for (vname, vdesc) in inc_vars {
                // Unicode case-insensitive match (matching KiCad's FindVariantNameCaseInsensitive):
                // open board's variant name casing and description win on collision.
                if !merged.iter().any(|(n, _)| same_variant_name(n, &vname)) {
                    merged.push((vname, vdesc));
                }
            }
            if merged.len() > before_len {
                let nodes: Vec<Sexpr> = merged.iter().map(|(n, d)| format_variant(n, d)).collect();
                out.push(list("variants", nodes));
            }
        }
        Ok(out)
    }
}
/// The text of what such a paste writes.
pub(crate) fn filed(n: &Sexpr) -> String {
    if matches!(n.key(), "general" | "layers" | "setup" | "embedded_files" | "net_chains" | "variants") { sections::as_filed(n) } else { n.compact() }
}

#[cfg(test)]
#[path = "append_board_tests.rs"]
mod tests;
