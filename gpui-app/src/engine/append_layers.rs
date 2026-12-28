//! Layer mapping for Append Board (`pcb_io_kicad_sexpr_parser.cpp:2715-2795`, `dialog_map_layers.cpp`).
use super::*;

/// One incoming board layer and its mapped destination layer (`None` = leave out).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerMapRow {
    /// Canonical KiCad layer name in the incoming board (e.g. `"In1.Cu"`, `"F.SilkS"`).
    pub source: String,
    /// Non-standard custom alias in the incoming board (empty if none or standard).
    pub source_alias: String,
    /// Whether this is a copper layer (`*.Cu`).
    pub copper: bool,
    /// KiCad 17.4's automatic destination match (same display name first, else same canonical name).
    pub auto_target: String,
    /// Active destination canonical layer name (`None` = leave out).
    pub target: Option<String>,
    /// True if `auto_target` is not enabled on the open board yet.
    pub is_new: bool,
    /// True if the incoming board gives this layer a custom alias that differs from the open board's.
    pub alias_differs: bool,
}

/// Pre-commit layer mapping plan for an appended board.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerPlan {
    pub rows: Vec<LayerMapRow>,
    /// True when KiCad 17.4 would open `DIALOG_MAP_LAYERS` (any new layer, swapped match, or differing alias).
    pub needs_prompt: bool,
    /// Permitted destination copper layers (`max(src_copper, dst_copper)`, rounded up to even).
    pub copper_choices: Vec<String>,
    /// Keep the open board's existing layer names (default `true`).
    pub keep_own_names: bool,
}

/// Counts of items affected when an incoming layer is left out (`target == None`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LayerLoss {
    pub source: String,
    pub tracks: usize,
    pub arcs: usize,
    pub zones: usize,
    /// Multi-layer zones that keep at least one other layer but lose copper/keepout on this layer.
    pub zones_trimmed: usize,
    /// Pads whose every layer was left out (dropped).
    pub pads_dropped: usize,
    /// Pads that lose this layer while keeping at least one other layer.
    pub pads_trimmed: usize,
    /// Backdrills / tertiary drills whose start or end layer was left out (dropped).
    pub backdrills: usize,
    /// Tracks or arcs on copper+mask that stay on copper but lose their mask opening.
    pub tracks_mask_dropped: usize,
    /// Graphics on copper+mask that stay on copper but lose their mask opening.
    pub graphics_mask_dropped: usize,
    /// Footprint stackups dropped because leaving out this layer leaves an odd/non-contiguous copper stack.
    pub stackups_dropped: usize,
    /// Footprint stackups that shrink on this layer while staying a valid even contiguous stack.
    pub stackups_trimmed: usize,
    /// `(private_layers ...)` lists that lose this layer (or vanish).
    pub private_layers_trimmed: usize,
    /// Mandatory footprint Reference/Value properties that stay on this layer.
    pub core_fields_kept: usize,
    pub texts: usize,
    pub graphics: usize,
    pub footprints: usize,
    /// Any other/unrecognized items naming this left-out layer.
    pub other: usize,
    /// Blind/buried vias widened to `B.Cu` (top kept, bottom was on this layer).
    pub vias_to_bcu: usize,
    /// Blind/buried vias widened to `F.Cu` (bottom kept, top was on this layer).
    pub vias_to_fcu: usize,
    /// Blind/buried vias widened to through (`F.Cu`–`B.Cu`, e.g. both ends left out or top was `F.Cu` and bottom left out).
    pub vias_through: usize,
}

impl LayerLoss {
    pub fn is_empty(&self) -> bool {
        self.tracks == 0
            && self.arcs == 0
            && self.zones == 0
            && self.zones_trimmed == 0
            && self.pads_dropped == 0
            && self.pads_trimmed == 0
            && self.backdrills == 0
            && self.tracks_mask_dropped == 0
            && self.graphics_mask_dropped == 0
            && self.stackups_dropped == 0
            && self.stackups_trimmed == 0
            && self.private_layers_trimmed == 0
            && self.core_fields_kept == 0
            && self.texts == 0
            && self.graphics == 0
            && self.footprints == 0
            && self.other == 0
            && self.vias_to_bcu == 0
            && self.vias_to_fcu == 0
            && self.vias_through == 0
    }

    pub fn summary(&self) -> String {
        let mut dropped = vec![];
        let mut push_to = |dst: &mut Vec<String>, n: usize, one: &str, many: &str| {
            if n == 1 {
                dst.push(format!("1 {one}"));
            } else if n > 1 {
                dst.push(format!("{n} {many}"));
            }
        };
        push_to(&mut dropped, self.tracks, "track", "tracks");
        push_to(&mut dropped, self.arcs, "arc", "arcs");
        push_to(&mut dropped, self.zones, "zone", "zones");
        push_to(&mut dropped, self.pads_dropped, "pad", "pads");
        push_to(&mut dropped, self.backdrills, "backdrill", "backdrills");
        push_to(&mut dropped, self.stackups_dropped, "footprint stackup", "footprint stackups");
        push_to(&mut dropped, self.texts, "text", "texts");
        push_to(&mut dropped, self.graphics, "graphic", "graphics");
        push_to(&mut dropped, self.footprints, "footprint", "footprints");
        push_to(&mut dropped, self.other, "other item", "other items");

        let mut parts = vec![];
        if !dropped.is_empty() {
            parts.push(format!("{} left out", dropped.join(", ")));
        }
        if self.zones_trimmed > 0 {
            let s = if self.zones_trimmed == 1 {
                "1 zone loses this layer".to_owned()
            } else {
                format!("{} zones lose this layer", self.zones_trimmed)
            };
            parts.push(s);
        }
        if self.pads_trimmed > 0 {
            let s = if self.pads_trimmed == 1 {
                "1 pad loses this layer".to_owned()
            } else {
                format!("{} pads lose this layer", self.pads_trimmed)
            };
            parts.push(s);
        }
        if self.tracks_mask_dropped > 0 {
            let s = if self.tracks_mask_dropped == 1 {
                "1 track loses its mask opening".to_owned()
            } else {
                format!("{} tracks lose their mask opening", self.tracks_mask_dropped)
            };
            parts.push(s);
        }
        if self.graphics_mask_dropped > 0 {
            let s = if self.graphics_mask_dropped == 1 {
                "1 graphic loses its mask opening".to_owned()
            } else {
                format!("{} graphics lose their mask opening", self.graphics_mask_dropped)
            };
            parts.push(s);
        }
        if self.stackups_trimmed > 0 {
            let s = if self.stackups_trimmed == 1 {
                "1 footprint stackup loses this layer".to_owned()
            } else {
                format!("{} footprint stackups lose this layer", self.stackups_trimmed)
            };
            parts.push(s);
        }
        if self.private_layers_trimmed > 0 {
            let s = if self.private_layers_trimmed == 1 {
                "1 private layer list loses this layer".to_owned()
            } else {
                format!("{} private layer lists lose this layer", self.private_layers_trimmed)
            };
            parts.push(s);
        }
        if self.core_fields_kept > 0 {
            let s = if self.core_fields_kept == 1 {
                format!("1 field stays on {}", self.source)
            } else {
                format!("{} fields stay on {}", self.core_fields_kept, self.source)
            };
            parts.push(s);
        }
        if self.vias_through > 0 {
            let s = if self.vias_through == 1 {
                "1 via now goes through to B.Cu".to_owned()
            } else {
                format!("{} vias now go through to B.Cu", self.vias_through)
            };
            parts.push(s);
        }
        if self.vias_to_bcu > 0 {
            let s = if self.vias_to_bcu == 1 {
                "1 via now reaches B.Cu".to_owned()
            } else {
                format!("{} vias now reach B.Cu", self.vias_to_bcu)
            };
            parts.push(s);
        }
        if self.vias_to_fcu > 0 {
            let s = if self.vias_to_fcu == 1 {
                "1 via now reaches F.Cu".to_owned()
            } else {
                format!("{} vias now reach F.Cu", self.vias_to_fcu)
            };
            parts.push(s);
        }
        if parts.is_empty() {
            format!("{}: 0 items left out", self.source)
        } else {
            format!("{}: {}", self.source, parts.join(", "))
        }
    }
}

/// Non-standard custom alias of a `(id "Name" kind ["Alias"])` layer node.
pub(super) fn custom_alias(n: &Sexpr) -> String {
    let name = n.arg(0);
    let a = n.arg(2);
    if a.is_empty() || a == "hide" || a == name || Some(a.as_str()) == standard_layer_name(&name) {
        String::new()
    } else {
        a
    }
}

fn display_name(n: &Sexpr) -> String {
    let a = custom_alias(n);
    if a.is_empty() { n.arg(0) } else { a }
}

fn copper_order(count: usize) -> Vec<String> {
    let n = count.max(2);
    let even = if n % 2 == 1 { n + 1 } else { n };
    let mut out = Vec::with_capacity(even);
    out.push("F.Cu".into());
    for i in 1..=(even - 2) {
        out.push(format!("In{i}.Cu"));
    }
    out.push("B.Cu".into());
    out
}

fn copper_rank(layer: &str) -> Option<usize> {
    if layer == "F.Cu" {
        return Some(0);
    }
    if layer == "B.Cu" {
        return Some(usize::MAX);
    }
    layer
        .strip_prefix("In")
        .and_then(|s| s.strip_suffix(".Cu"))
        .and_then(|n| n.parse::<usize>().ok())
}

fn is_copper_name(layer: &str) -> bool {
    layer.ends_with(".Cu")
}

fn is_mask_name(layer: &str) -> bool {
    matches!(layer, "F.Mask" | "B.Mask")
}

/// Whether `mask` is allowed alongside `copper` in KiCad 17.4 (`parseLayersForCuItemWithSoldermask`,
/// `pcb_io_kicad_sexpr_parser.cpp:2884-2901`).
fn mask_compatible_with_copper(copper: &str, mask: &str) -> bool {
    matches!((copper, mask), ("F.Cu", "F.Mask") | ("B.Cu", "B.Mask"))
}

/// Whether `copper_layers` forms a valid contiguous even KiCad copper stackup (`F.Cu`, `In1..InN`, `B.Cu`)
/// as required by `parseFOOTPRINT` (`pcb_io_kicad_sexpr_parser.cpp:7304-7315`).
fn is_valid_footprint_stackup_copper(copper_layers: &[String]) -> bool {
    let n = copper_layers.len();
    if n < 2 || n % 2 != 0 {
        return false;
    }
    let expected: HashSet<String> = copper_order(n).into_iter().collect();
    let got: HashSet<&String> = copper_layers.iter().collect();
    got.len() == n && expected.iter().all(|e| got.contains(e))
}

/// Layer tokens that are wildcards or KiCad keywords (`Inner`, `pad_bbox`, `auto`), never real single layers.
fn is_special_layer_token(layer: &str) -> bool {
    layer.is_empty()
        || layer.contains('*')
        || layer.contains('&')
        || matches!(layer, "Inner" | "pad_bbox" | "auto")
}

/// Compute KiCad 17.4's automatic layer mapping plan between `theirs` and `own_layers`.
pub fn plan_layers(own_layers: &Sexpr, theirs: &Sexpr) -> LayerPlan {
    let own_copper = grown::copper_in(own_layers);
    let their_copper = grown::copper_in(theirs);
    let copper_choices = copper_order(own_copper.max(their_copper));

    let own_entries: Vec<(String, String, String, bool)> = own_layers
        .items()
        .iter()
        .skip(1)
        .map(|n| {
            let canonical = n.arg(0);
            let alias = custom_alias(n);
            let disp = display_name(n);
            let copper = canonical.ends_with(".Cu");
            (canonical, alias, disp, copper)
        })
        .collect();

    let mut rows = vec![];
    let mut needs_prompt = false;

    for n in theirs.items().iter().skip(1) {
        let source = n.arg(0);
        if source.is_empty() {
            continue;
        }
        let source_alias = custom_alias(n);
        let source_disp = display_name(n);
        let copper = source.ends_with(".Cu");

        // Auto-match (matching `remapAppendedLayers` in `pcb_io_kicad_sexpr_parser.cpp:2752`):
        // prefer an enabled destination layer with the same display name (within permitted layers),
        // otherwise keep the same canonical layer.
        let name_match = if copper {
            own_entries
                .iter()
                .find(|(_, _, disp, is_cu)| *is_cu && *disp == source_disp)
                .map(|(c, _, _, _)| c.clone())
        } else {
            None
        };
        let auto_target = name_match.unwrap_or_else(|| source.clone());
        let own_at_target = own_entries.iter().find(|(c, _, _, _)| c == &auto_target);
        let is_new = own_at_target.is_none();
        let alias_differs = !source_alias.is_empty()
            && own_at_target.is_some_and(|(_, own_alias, _, _)| *own_alias != source_alias);

        if is_new || auto_target != source || alias_differs {
            needs_prompt = true;
        }

        rows.push(LayerMapRow {
            source,
            source_alias,
            copper,
            target: Some(auto_target.clone()),
            auto_target,
            is_new,
            alias_differs,
        });
    }

    LayerPlan {
        rows,
        needs_prompt,
        copper_choices,
        keep_own_names: true,
    }
}

/// Destination layers that have two or more incoming layers mapped to them.
pub fn duplicate_targets(rows: &[LayerMapRow]) -> Vec<(String, Vec<String>)> {
    let mut order: Vec<String> = vec![];
    let mut by_target: HashMap<String, Vec<String>> = HashMap::new();
    for r in rows {
        if let Some(t) = &r.target {
            if !by_target.contains_key(t) {
                order.push(t.clone());
            }
            by_target.entry(t.clone()).or_default().push(r.source.clone());
        }
    }
    order
        .into_iter()
        .filter_map(|t| {
            let srcs = by_target.remove(&t)?;
            (srcs.len() > 1).then_some((t, srcs))
        })
        .collect()
}

fn is_through_via(via: &Sexpr) -> bool {
    let special = via
        .items()
        .iter()
        .skip(1)
        .any(|c| matches!(c.text().as_str(), "blind" | "micro"));
    if special {
        return false;
    }
    via.get("layers").is_some_and(|l| {
        let a = l.arg(0);
        let b = l.arg(1);
        (a == "F.Cu" && b == "B.Cu") || (a == "B.Cu" && b == "F.Cu")
    })
}

fn node_layers_list(node: &Sexpr) -> Vec<String> {
    if let Some(ls) = node.get("layers") {
        (0..ls.items().len().saturating_sub(1))
            .map(|i| ls.arg(i))
            .filter(|s| !s.is_empty())
            .collect()
    } else if let Some(l) = node.get("layer") {
        let s = l.arg(0);
        if s.is_empty() { vec![] } else { vec![s] }
    } else {
        vec![]
    }
}

fn is_core_property(node: &Sexpr) -> bool {
    node.key() == "property"
        && matches!(
            node.arg(0).as_str(),
            "Reference" | "Value" | "Footprint" | "Datasheet" | "Description"
        )
}

/// Collect every real layer name referenced anywhere inside `node` (excluding special tokens).
fn collect_nested_layer_refs(node: &Sexpr, out: &mut HashSet<String>) {
    match node.key() {
        "layer" => {
            let l = node.arg(0);
            if !is_special_layer_token(&l) {
                out.insert(l);
            }
        }
        "layers" | "zone_layer_connections" | "private_layers" => {
            for i in 0..node.items().len().saturating_sub(1) {
                let l = node.arg(i);
                if !is_special_layer_token(&l) {
                    out.insert(l);
                }
            }
        }
        _ => {
            for child in node.items().iter().skip(1) {
                collect_nested_layer_refs(child, out);
            }
        }
    }
}

fn remap_name<'a>(layer: &'a str, map: &'a HashMap<&'a str, Option<&'a str>>) -> Option<&'a str> {
    if is_special_layer_token(layer) {
        return Some(layer);
    }
    match map.get(layer) {
        Some(mapped) => *mapped,
        None => Some(layer),
    }
}

/// Inspect a copper+mask item (`segment`, `arc`, or `gr_*`/`fp_*` with `(layers ...)`):
/// returns `(dropped, mask_dropped_by_omit, mask_dropped_by_remap)`.
fn classify_cu_mask_item(
    node: &Sexpr,
    map: &HashMap<&str, Option<&str>>,
) -> (Option<String>, Option<String>, bool) {
    let ls = node_layers_list(node);
    let cu_orig: Vec<&String> = ls.iter().filter(|l| is_copper_name(l)).collect();
    let mask_orig: Vec<&String> = ls.iter().filter(|l| is_mask_name(l)).collect();
    if cu_orig.is_empty() {
        // Non-copper graphic/item: dropped if all its layers are omitted.
        let omitted_l = ls
            .iter()
            .find(|l| !is_special_layer_token(l) && remap_name(l, map).is_none())
            .cloned();
        let any_kept = ls
            .iter()
            .any(|l| is_special_layer_token(l) || remap_name(l, map).is_some());
        return (if any_kept { None } else { omitted_l }, None, false);
    }
    let cu_mapped: Vec<(&str, &str)> = cu_orig
        .iter()
        .filter_map(|l| remap_name(l, map).map(|dst| (l.as_str(), dst)))
        .collect();
    if cu_mapped.is_empty() {
        // Copper layer was left out -> item MUST be dropped (KiCad refuses mask-only track/cu-graphic).
        return (Some(cu_orig[0].clone()), None, false);
    }
    // Copper stays; check soldermask opening if present.
    if let Some(m) = mask_orig.first() {
        match remap_name(m, map) {
            None => return (None, Some((*m).clone()), false),
            Some(m_dst) => {
                let (_, cu_dst) = cu_mapped[0];
                if !mask_compatible_with_copper(cu_dst, m_dst) {
                    return (None, None, true);
                }
            }
        }
    }
    (None, None, false)
}

fn count_item_loss(
    node: &Sexpr,
    omitted: &HashSet<&str>,
    map: &HashMap<&str, Option<&str>>,
    losses: &mut HashMap<String, LayerLoss>,
) {
    match node.key() {
        "segment" | "arc" => {
            let (dropped_l, mask_omitted_l, _) = classify_cu_mask_item(node, map);
            if let Some(l) = dropped_l
                && let Some(entry) = losses.get_mut(&l)
            {
                if node.key() == "segment" {
                    entry.tracks += 1;
                } else {
                    entry.arcs += 1;
                }
            } else if let Some(m) = mask_omitted_l
                && let Some(entry) = losses.get_mut(&m)
            {
                entry.tracks_mask_dropped += 1;
            }
        }
        "via" => {
            if !is_through_via(node)
                && let Some(ls) = node.get("layers")
            {
                let a = ls.arg(0);
                let b = ls.arg(1);
                let a_om = omitted.contains(a.as_str());
                let b_om = omitted.contains(b.as_str());
                if a_om && b_om {
                    if let Some(entry) = losses.get_mut(&a) {
                        entry.vias_through += 1;
                    }
                    if b != a
                        && let Some(entry) = losses.get_mut(&b)
                    {
                        entry.vias_through += 1;
                    }
                } else if b_om {
                    if let Some(entry) = losses.get_mut(&b) {
                        if a == "F.Cu" {
                            entry.vias_through += 1;
                        } else {
                            entry.vias_to_bcu += 1;
                        }
                    }
                } else if a_om {
                    if let Some(entry) = losses.get_mut(&a) {
                        if b == "B.Cu" {
                            entry.vias_through += 1;
                        } else {
                            entry.vias_to_fcu += 1;
                        }
                    }
                }
            }
            for child in node.items().iter().skip(1) {
                if matches!(child.key(), "backdrill" | "tertiary_drill") {
                    count_item_loss(child, omitted, map, losses);
                }
            }
        }
        "backdrill" | "tertiary_drill" => {
            if let Some(ls) = node.get("layers") {
                let a = ls.arg(0);
                let b = ls.arg(1);
                if omitted.contains(a.as_str()) {
                    if let Some(entry) = losses.get_mut(&a) {
                        entry.backdrills += 1;
                    }
                } else if omitted.contains(b.as_str())
                    && let Some(entry) = losses.get_mut(&b)
                {
                    entry.backdrills += 1;
                }
            }
        }
        "zone" => {
            let ls = node_layers_list(node);
            let omitted_here: Vec<&String> = ls
                .iter()
                .filter(|l| !is_special_layer_token(l) && omitted.contains(l.as_str()))
                .collect();
            if !omitted_here.is_empty() {
                let any_kept = ls
                    .iter()
                    .any(|l| is_special_layer_token(l) || !omitted.contains(l.as_str()));
                for l in omitted_here {
                    if let Some(entry) = losses.get_mut(l) {
                        if any_kept {
                            entry.zones_trimmed += 1;
                        } else {
                            entry.zones += 1;
                        }
                    }
                }
            }
        }
        "pad" => {
            let ls = node_layers_list(node);
            let any_pad_layer_kept = ls.is_empty()
                || ls
                    .iter()
                    .any(|l| is_special_layer_token(l) || !omitted.contains(l.as_str()));
            if !any_pad_layer_kept {
                if let Some(l) = ls.iter().find(|l| omitted.contains(l.as_str()))
                    && let Some(entry) = losses.get_mut(l)
                {
                    entry.pads_dropped += 1;
                }
                return;
            }
            // Pad survives; check if it loses any layer in (layers ...), (padstack ...), or (zone_layer_connections ...),
            // and count any omitted backdrill/tertiary_drill separately.
            let mut pad_refs = HashSet::new();
            for child in node.items().iter().skip(1) {
                if matches!(child.key(), "backdrill" | "tertiary_drill") {
                    count_item_loss(child, omitted, map, losses);
                } else {
                    collect_nested_layer_refs(child, &mut pad_refs);
                }
            }
            for l in pad_refs {
                if let Some(entry) = losses.get_mut(&l) {
                    entry.pads_trimmed += 1;
                }
            }
        }
        "stackup" => {
            // Footprint `(stackup (layer "F.Cu") (layer "In1.Cu") ...)`:
            // if leaving out a layer causes an odd or non-contiguous copper stack, the stackup is dropped.
            let mut omitted_in_stack: Vec<String> = vec![];
            let mut kept_cu: Vec<String> = vec![];
            for child in node.all("layer") {
                let l = child.arg(0);
                if omitted.contains(l.as_str()) {
                    omitted_in_stack.push(l);
                } else if let Some(dst) = remap_name(&l, map)
                    && is_copper_name(dst)
                    && !kept_cu.iter().any(|c| c == dst)
                {
                    kept_cu.push(dst.to_owned());
                }
            }
            if !omitted_in_stack.is_empty() {
                if !is_valid_footprint_stackup_copper(&kept_cu) {
                    if let Some(entry) = losses.get_mut(&omitted_in_stack[0]) {
                        entry.stackups_dropped += 1;
                    }
                } else {
                    for l in omitted_in_stack {
                        if let Some(entry) = losses.get_mut(&l) {
                            entry.stackups_trimmed += 1;
                        }
                    }
                }
            }
        }
        "private_layers" => {
            for i in 0..node.items().len().saturating_sub(1) {
                let l = node.arg(i);
                if let Some(entry) = losses.get_mut(&l) {
                    entry.private_layers_trimmed += 1;
                }
            }
        }
        "gr_text" | "gr_text_box" | "fp_text" | "fp_text_box" => {
            if let Some(l) = node.get("layer").map(|l| l.arg(0))
                && let Some(entry) = losses.get_mut(&l)
            {
                entry.texts += 1;
            }
        }
        "property" => {
            if let Some(l) = node.get("layer").map(|l| l.arg(0))
                && let Some(entry) = losses.get_mut(&l)
            {
                if is_core_property(node) {
                    entry.core_fields_kept += 1;
                } else {
                    entry.texts += 1;
                }
            }
        }
        "gr_line" | "gr_rect" | "gr_circle" | "gr_arc" | "gr_poly" | "gr_curve"
        | "gr_ellipse" | "fp_line" | "fp_rect" | "fp_circle" | "fp_arc" | "fp_poly"
        | "fp_curve" | "fp_ellipse" => {
            if node.get("layers").is_some() {
                let (dropped_l, mask_omitted_l, _) = classify_cu_mask_item(node, map);
                if let Some(l) = dropped_l
                    && let Some(entry) = losses.get_mut(&l)
                {
                    entry.graphics += 1;
                } else if let Some(m) = mask_omitted_l
                    && let Some(entry) = losses.get_mut(&m)
                {
                    entry.graphics_mask_dropped += 1;
                }
                return;
            }
            if let Some(l) = node.get("layer").map(|l| l.arg(0))
                && let Some(entry) = losses.get_mut(&l)
            {
                entry.graphics += 1;
                return;
            }
            for child in node.items().iter().skip(1) {
                count_item_loss(child, omitted, map, losses);
            }
        }
        "image" | "barcode" | "point" | "target" | "dimension" | "table" | "table_cell" => {
            if let Some(l) = node.get("layer").map(|l| l.arg(0))
                && let Some(entry) = losses.get_mut(&l)
            {
                entry.graphics += 1;
                return;
            }
            for child in node.items().iter().skip(1) {
                count_item_loss(child, omitted, map, losses);
            }
        }
        "footprint" => {
            let fp_layer = node.get("layer").map(|l| l.arg(0)).unwrap_or_default();
            if let Some(entry) = losses.get_mut(&fp_layer) {
                entry.footprints += 1;
                return;
            }
            for child in node.items().iter().skip(1) {
                count_item_loss(child, omitted, map, losses);
            }
        }
        "cells" | "primitives" | "generated" => {
            if let Some(l) = node.get("layer").map(|l| l.arg(0))
                && let Some(entry) = losses.get_mut(&l)
            {
                entry.other += 1;
                return;
            }
            for child in node.items().iter().skip(1) {
                count_item_loss(child, omitted, map, losses);
            }
        }
        "group" | "constraint" => {}
        _ => {
            // Any unrecognized item kind that references an omitted layer is reported explicitly,
            // never silently dropped or silently kept.
            let mut refs = HashSet::new();
            collect_nested_layer_refs(node, &mut refs);
            for l in refs {
                if let Some(entry) = losses.get_mut(&l) {
                    entry.other += 1;
                }
            }
        }
    }
}

/// Count items in `items` that will be left out, trimmed, or widened for every row with `target == None`.
pub fn count_layer_losses(items: &[Sexpr], rows: &[LayerMapRow]) -> Vec<LayerLoss> {
    let omitted: HashSet<&str> = rows
        .iter()
        .filter(|r| r.target.is_none())
        .map(|r| r.source.as_str())
        .collect();
    if omitted.is_empty() {
        return vec![];
    }
    let map: HashMap<&str, Option<&str>> = rows
        .iter()
        .map(|r| (r.source.as_str(), r.target.as_deref()))
        .collect();
    let mut losses: HashMap<String, LayerLoss> = rows
        .iter()
        .filter(|r| r.target.is_none())
        .map(|r| {
            (
                r.source.clone(),
                LayerLoss {
                    source: r.source.clone(),
                    ..LayerLoss::default()
                },
            )
        })
        .collect();

    for item in items {
        count_item_loss(item, &omitted, &map, &mut losses);
    }

    rows.iter()
        .filter(|r| r.target.is_none())
        .filter_map(|r| losses.remove(&r.source))
        .collect()
}

/// Count non-omit remap effects (e.g. a track with mask opening mapped to an inner/opposite copper
/// layer loses its mask opening, a backdrill whose start and end map to one layer is dropped, or a
/// footprint stackup becomes odd/non-contiguous and is dropped).
pub fn count_remap_effects(items: &[Sexpr], rows: &[LayerMapRow]) -> Vec<String> {
    let map: HashMap<&str, Option<&str>> = rows
        .iter()
        .map(|r| (r.source.as_str(), r.target.as_deref()))
        .collect();
    let mut tracks_mask = 0usize;
    let mut graphics_mask = 0usize;
    let mut backdrills_collapsed = 0usize;
    let mut stackups_collapsed = 0usize;

    fn walk(
        node: &Sexpr,
        map: &HashMap<&str, Option<&str>>,
        tracks_mask: &mut usize,
        graphics_mask: &mut usize,
        backdrills_collapsed: &mut usize,
        stackups_collapsed: &mut usize,
    ) {
        match node.key() {
            "segment" | "arc" => {
                let (_, _, by_remap) = classify_cu_mask_item(node, map);
                if by_remap {
                    *tracks_mask += 1;
                }
            }
            "gr_line" | "gr_rect" | "gr_circle" | "gr_arc" | "gr_poly" | "gr_curve"
            | "gr_ellipse" | "fp_line" | "fp_rect" | "fp_circle" | "fp_arc" | "fp_poly"
            | "fp_curve" | "fp_ellipse" => {
                if node.get("layers").is_some() {
                    let (_, _, by_remap) = classify_cu_mask_item(node, map);
                    if by_remap {
                        *graphics_mask += 1;
                    }
                }
            }
            "backdrill" | "tertiary_drill" => {
                if let Some(ls) = node.get("layers") {
                    let a = ls.arg(0);
                    let b = ls.arg(1);
                    if let (Some(na), Some(nb)) = (remap_name(&a, map), remap_name(&b, map))
                        && na == nb
                    {
                        *backdrills_collapsed += 1;
                    }
                }
            }
            "stackup" => {
                let mut any_omitted = false;
                let mut kept_cu: Vec<String> = vec![];
                for child in node.all("layer") {
                    let l = child.arg(0);
                    match remap_name(&l, map) {
                        None => any_omitted = true,
                        Some(dst) => {
                            if is_copper_name(dst) && !kept_cu.iter().any(|c| c == dst) {
                                kept_cu.push(dst.to_owned());
                            }
                        }
                    }
                }
                if !any_omitted && !kept_cu.is_empty() && !is_valid_footprint_stackup_copper(&kept_cu) {
                    *stackups_collapsed += 1;
                }
            }
            _ => {
                for child in node.items().iter().skip(1) {
                    walk(child, map, tracks_mask, graphics_mask, backdrills_collapsed, stackups_collapsed);
                }
            }
        }
    }

    for item in items {
        walk(item, &map, &mut tracks_mask, &mut graphics_mask, &mut backdrills_collapsed, &mut stackups_collapsed);
    }

    let mut notes = vec![];
    if tracks_mask > 0 {
        notes.push(if tracks_mask == 1 {
            "1 track loses its mask opening".into()
        } else {
            format!("{tracks_mask} tracks lose their mask opening")
        });
    }
    if graphics_mask > 0 {
        notes.push(if graphics_mask == 1 {
            "1 graphic loses its mask opening".into()
        } else {
            format!("{graphics_mask} graphics lose their mask opening")
        });
    }
    if backdrills_collapsed > 0 {
        notes.push(if backdrills_collapsed == 1 {
            "1 backdrill left out (start and end mapped to same layer)".into()
        } else {
            format!("{backdrills_collapsed} backdrills left out (start and end mapped to same layer)")
        });
    }
    if stackups_collapsed > 0 {
        notes.push(if stackups_collapsed == 1 {
            "1 footprint stackup dropped".into()
        } else {
            format!("{stackups_collapsed} footprint stackups dropped")
        });
    }
    notes
}

/// Rewrite `(layer "X" ...)` in place, preserving any trailing atoms/children (e.g. `knockout`,
/// or padstack per-layer `(size ...)` / `(shape ...)`). Returns `false` if `"X"` was left out.
fn remap_layer_expr(layer_expr: &mut Sexpr, map: &HashMap<&str, Option<&str>>) -> bool {
    let cur = layer_expr.arg(0);
    if is_special_layer_token(&cur) {
        return true;
    }
    match remap_name(&cur, map) {
        Some(next) => {
            if next != cur && layer_expr.items().len() >= 2 {
                layer_expr.items_mut()[1] = quote(next);
            }
            true
        }
        None => false,
    }
}

/// Rewrite `(layers "X" "Y" ...)`, `(zone_layer_connections "X" ...)`, or `(private_layers "X" ...)` in place.
/// Returns the number of remaining layer entries.
fn remap_layers_seq(seq_expr: &mut Sexpr, map: &HashMap<&str, Option<&str>>) -> usize {
    let key = seq_expr.key().to_owned();
    let mut out: Vec<String> = vec![];
    for i in 0..seq_expr.items().len().saturating_sub(1) {
        let cur = seq_expr.arg(i);
        if cur.is_empty() {
            continue;
        }
        if let Some(next) = remap_name(&cur, map)
            && !out.iter().any(|e| e == next)
        {
            out.push(next.to_owned());
        }
    }
    let count = out.len();
    *seq_expr = list(&key, out.iter().map(|s| quote(s)));
    count
}

/// Rewrite a copper+soldermask `(layers ...)` item (`segment`, `arc`, or copper `gr_*`/`fp_*`).
/// Enforces KiCad 17.4's `parseLayersForCuItemWithSoldermask` (`pcb_io_kicad_sexpr_parser.cpp:2884-2901`):
/// - If copper was present and is now left out -> drop the item (`false`).
/// - If copper stays but mask is left out or incompatible with the mapped copper layer -> drop the
///   mask layer and any `(solder_mask_margin ...)` child, converting single remaining layer to `(layer ...)`.
fn remap_cu_mask_item(node: &mut Sexpr, map: &HashMap<&str, Option<&str>>) -> bool {
    let Some(ls_idx) = node.items().iter().position(|c| c.key() == "layers") else {
        return true;
    };
    let orig = node_layers_list(node);
    let had_copper = orig.iter().any(|l| is_copper_name(l));
    let kept_count = remap_layers_seq(&mut node.items_mut()[ls_idx], map);
    if kept_count == 0 {
        return false;
    }
    let after = node_layers_list(node);
    if had_copper {
        let cu_after: Vec<String> = after.iter().filter(|l| is_copper_name(l)).cloned().collect();
        if cu_after.is_empty() {
            return false;
        }
        let cu = &cu_after[0];
        let mut filtered: Vec<String> = vec![cu.clone()];
        let mut mask_kept = false;
        for l in &after {
            if is_mask_name(l) && mask_compatible_with_copper(cu, l) && !mask_kept {
                filtered.push(l.clone());
                mask_kept = true;
            }
        }
        if !mask_kept {
            node.items_mut()[ls_idx] = list("layer", [quote(cu)]);
            node.items_mut().retain(|c| c.key() != "solder_mask_margin");
        } else {
            node.items_mut()[ls_idx] = list("layers", filtered.iter().map(|s| quote(s)));
        }
    }
    true
}

fn remap_via_span(via: &mut Sexpr, map: &HashMap<&str, Option<&str>>) {
    if is_through_via(via) {
        return;
    }
    let Some(ls) = via.get_mut("layers") else {
        return;
    };
    let orig_a = ls.arg(0);
    let orig_b = ls.arg(1);
    if orig_a.is_empty() || orig_b.is_empty() {
        return;
    }
    // Matches KiCad 17.4 (`pcb_io_kicad_sexpr_parser.cpp:1690-1698`):
    // if top end layer is left out -> F.Cu; if bottom end layer is left out -> B.Cu.
    let mut top = remap_name(&orig_a, map).unwrap_or("F.Cu").to_owned();
    let mut bot = remap_name(&orig_b, map).unwrap_or("B.Cu").to_owned();
    if top == bot {
        top = "F.Cu".into();
        bot = "B.Cu".into();
    } else if let (Some(ra), Some(rb)) = (copper_rank(&top), copper_rank(&bot))
        && ra > rb
    {
        std::mem::swap(&mut top, &mut bot);
    }
    *ls = list("layers", [quote(&top), quote(&bot)]);
    if top == "F.Cu" && bot == "B.Cu" {
        via.items_mut()
            .retain(|c| !matches!(c.text().as_str(), "blind" | "micro"));
    }
}

/// Rewrite `(backdrill ...)` or `(tertiary_drill ...)` in vias and pads (`pcb_io_kicad_sexpr_parser.cpp:7559, 9393`).
/// Its `(layers start end)` is an ordered two-layer pair: never dedupe or shorten it. If either
/// layer is left out or both map to the same layer, drop the entire backdrill/tertiary_drill node.
fn remap_backdrill(node: &mut Sexpr, map: &HashMap<&str, Option<&str>>) -> bool {
    let Some(ls) = node.get_mut("layers") else {
        return true;
    };
    let orig_a = ls.arg(0);
    let orig_b = ls.arg(1);
    if orig_a.is_empty() || orig_b.is_empty() {
        return false;
    }
    let (Some(na), Some(nb)) = (remap_name(&orig_a, map), remap_name(&orig_b, map)) else {
        return false;
    };
    if na == nb {
        return false;
    }
    *ls = list("layers", [quote(na), quote(nb)]);
    true
}

/// Rewrite footprint `(stackup (layer "F.Cu") (layer "In1.Cu") ...)`:
/// map EVERY `(layer ...)` child (not just the first) and enforce KiCad 17.4's even + contiguous
/// copper stackup rule (`pcb_io_kicad_sexpr_parser.cpp:7304-7315`), dropping the stackup node if
/// leaving out or collapsing layers invalidates the copper stack.
fn remap_footprint_stackup(node: &mut Sexpr, map: &HashMap<&str, Option<&str>>) -> bool {
    let mut seen: HashSet<String> = HashSet::new();
    let mut kept_cu: Vec<String> = vec![];
    node.items_mut().retain_mut(|child| {
        if child.key() == "layer" {
            if !remap_layer_expr(child, map) {
                return false;
            }
            let target = child.arg(0);
            if !seen.insert(target.clone()) {
                return false;
            }
            if is_copper_name(&target) {
                kept_cu.push(target);
            }
            return true;
        }
        true
    });
    if !is_valid_footprint_stackup_copper(&kept_cu) {
        return false;
    }
    // Keep copper `(layer ...)` children in KiCad copper order (`F.Cu`, `In1.Cu`, ..., `B.Cu`).
    let mut non_layer: Vec<Sexpr> = vec![];
    let mut layer_nodes: Vec<Sexpr> = vec![];
    for child in node.items_mut().drain(1..) {
        if child.key() == "layer" {
            layer_nodes.push(child);
        } else {
            non_layer.push(child);
        }
    }
    layer_nodes.sort_by_key(|l| copper_rank(&l.arg(0)).unwrap_or(usize::MAX - 1));
    node.items_mut().extend(non_layer);
    node.items_mut().extend(layer_nodes);
    true
}

/// Recursively rewrite EVERY layer reference inside `node` (items, padstacks, backdrill/tertiary_drill,
/// footprint stackups, private_layers, zone_layer_connections, per-layer zone properties, dimension
/// text, table cells, generated items, images, barcodes, ellipses, points, etc.).
/// Returns `false` if `node` should be dropped.
fn remap_node(node: &mut Sexpr, map: &HashMap<&str, Option<&str>>) -> bool {
    if !matches!(node, Sexpr::List(_)) {
        return true;
    }
    let key = node.key().to_owned();
    match key.as_str() {
        // Standalone `(layer ...)` inside a padstack or other container: rewrite or drop.
        "layer" => return remap_layer_expr(node, map),
        // Standalone `(layers ...)` or `(zone_layer_connections ...)`: rewrite in place.
        "layers" | "zone_layer_connections" => {
            remap_layers_seq(node, map);
            return true;
        }
        // `(private_layers "In1.Cu" ...)`: rewrite; drop if empty.
        "private_layers" => {
            return remap_layers_seq(node, map) > 0;
        }
        // Backdrill / tertiary_drill: ordered 2-layer pair; drop whole node if omitted or collapsed.
        "backdrill" | "tertiary_drill" => {
            return remap_backdrill(node, map);
        }
        // Footprint `(stackup (layer ...) ...)`: remap all layer children, drop if odd/non-contiguous.
        "stackup" => {
            return remap_footprint_stackup(node, map);
        }
        // Padstack holds per-layer `(layer "In1.Cu" (shape ...) (size ...))` entries.
        "padstack" => {
            let mut seen: HashSet<String> = HashSet::new();
            node.items_mut().retain_mut(|child| {
                if child.key() == "layer" {
                    if !remap_layer_expr(child, map) {
                        return false;
                    }
                    let target = child.arg(0);
                    return seen.insert(target);
                }
                remap_node(child, map)
            });
            return true;
        }
        // Vias: widen blind/buried span if an end layer is left out, then walk nested padstack / backdrill / zone_layer_connections.
        "via" => {
            remap_via_span(node, map);
            node.items_mut().retain_mut(|child| {
                if child.key() == "layers" {
                    return true;
                }
                remap_node(child, map)
            });
            return true;
        }
        // Pads: drop pad if its `(layers ...)` becomes empty; otherwise walk nested padstack / backdrill / zone_layer_connections / primitives.
        "pad" => {
            if let Some(ls_idx) = node.items().iter().position(|c| c.key() == "layers")
                && remap_layers_seq(&mut node.items_mut()[ls_idx], map) == 0
            {
                return false;
            }
            node.items_mut().retain_mut(|child| {
                if child.key() == "layers" {
                    return true;
                }
                remap_node(child, map)
            });
            return true;
        }
        // Tracks, arcs, and graphics with `(layers ...)` soldermask openings.
        "segment" | "arc" | "gr_line" | "gr_rect" | "gr_circle" | "gr_arc" | "gr_poly"
        | "gr_curve" | "gr_ellipse" | "fp_line" | "fp_rect" | "fp_circle" | "fp_arc"
        | "fp_poly" | "fp_curve" | "fp_ellipse"
            if node.get("layers").is_some() =>
        {
            if !remap_cu_mask_item(node, map) {
                return false;
            }
            node.items_mut().retain_mut(|child| {
                if matches!(child.key(), "layer" | "layers") {
                    return true;
                }
                remap_node(child, map)
            });
            return true;
        }
        _ => {}
    }

    // Generic container/item rule:
    // 1. If this node has a direct `(layer "X" ...)` attribute, rewrite it; drop the node if omitted
    //    (except mandatory footprint properties like Reference/Value).
    if let Some(l_idx) = node.items().iter().position(|c| c.key() == "layer") {
        let keep = remap_layer_expr(&mut node.items_mut()[l_idx], map);
        if !keep && !is_core_property(node) {
            return false;
        }
    }
    // 2. If this node has a direct `(layers ...)` attribute (zones, etc.), rewrite it; drop if empty.
    if let Some(ls_idx) = node.items().iter().position(|c| c.key() == "layers") {
        let kept = remap_layers_seq(&mut node.items_mut()[ls_idx], map);
        if kept == 0 {
            return false;
        }
    }
    // 3. Recursively walk all other children (dimension gr_text, table cells, zone filled_polygons
    //    & per-layer properties, footprint children, generated items, etc.).
    node.items_mut().retain_mut(|child| {
        if matches!(child.key(), "layer" | "layers") {
            return true;
        }
        remap_node(child, map)
    });
    true
}

/// Apply `rows` to `clip.layers` and every item in `clip.items` recursively.
pub(super) fn apply_layer_map(
    clip: &mut Clip,
    rows: &[LayerMapRow],
    keep_own_names: bool,
) {
    let map: HashMap<&str, Option<&str>> = rows
        .iter()
        .map(|r| (r.source.as_str(), r.target.as_deref()))
        .collect();

    // Rewrite `clip.layers` to contain only the mapped destination layers.
    if let Some(orig_layers) = clip.layers.take() {
        let mut seen: HashSet<String> = HashSet::new();
        let mut new_layers: Vec<Sexpr> = vec![];
        for n in orig_layers.items().iter().skip(1) {
            let src = n.arg(0);
            let Some(Some(dst)) = map.get(src.as_str()) else {
                continue;
            };
            if !seen.insert((*dst).to_owned()) {
                continue;
            }
            let kind = n.arg(1);
            let alias = custom_alias(n);
            let id = n.key();
            let mut entry = vec![atom(id), quote(dst), atom(&kind)];
            if !alias.is_empty() && (!keep_own_names || *dst == src) {
                entry.push(quote(&alias));
            }
            new_layers.push(Sexpr::List(entry));
        }
        clip.layers = Some(list("layers", new_layers));
    }

    // Rewrite or drop every item recursively.
    let mut dropped_uuids: HashSet<String> = HashSet::new();
    let item_uuid = |n: &Sexpr| {
        n.get("uuid")
            .map(|u| u.arg(0).to_lowercase())
            .unwrap_or_default()
    };

    clip.items.retain_mut(|item| {
        let keep = remap_node(item, &map);
        if !keep {
            let u = item_uuid(item);
            if !u.is_empty() {
                dropped_uuids.insert(u);
            }
        }
        keep
    });

    if !dropped_uuids.is_empty() {
        clip.items.retain_mut(|item| {
            if item.key() != "group" {
                return true;
            }
            if let Some(members) = item.get_mut("members") {
                members.items_mut().retain(|m| {
                    m.text() == "members" || !dropped_uuids.contains(&m.text().to_lowercase())
                });
                members.items().len() > 1
            } else {
                true
            }
        });
    }
}

/// Return any layer name still referenced inside `items` that was mapped away (to `None` or a
/// different layer that no other row mapped back onto it). Useful as a post-remap invariant check.
pub fn leftover_mapped_layers(root: &Sexpr, rows: &[LayerMapRow]) -> Vec<String> {
    let targeted: HashSet<&str> = rows
        .iter()
        .filter_map(|r| r.target.as_deref())
        .collect();
    let gone: HashSet<&str> = rows
        .iter()
        .filter(|r| !targeted.contains(r.source.as_str()))
        .map(|r| r.source.as_str())
        .collect();
    if gone.is_empty() {
        return vec![];
    }
    let mut refs = HashSet::new();
    for child in root.items().iter().skip(1) {
        if matches!(child.key(), "layers" | "setup" | "general" | "paper" | "page" | "version" | "generator" | "generator_version" | "host") {
            continue;
        }
        collect_nested_layer_refs(child, &mut refs);
    }
    let mut found: Vec<String> = refs.into_iter().filter(|l| gone.contains(l.as_str())).collect();
    found.sort();
    found
}
