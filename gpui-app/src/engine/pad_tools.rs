//! PCB Pad Settings actions (`pcbnew.PadTool.CopyPadSettings`, `ApplyPadSettings`,
//! `PushPadSettings`), mirroring KiCad 17.4 `PAD::ImportSettingsFrom` (`pad.cpp:2916-2995`) and
//! `doPushPadProperties` (`pad_tool.cpp:552-630`).

use crate::editors::sexpr::{Sexpr, atom, list, num, quote};
use super::{Batch, Doc, KB_ITEM_FOOTPRINT, KB_NONE, R};

/// Snapshot of a pad's transferable settings plus its parent footprint's board rotation
/// (needed so relative pad orientation `src_pad_rot - src_fp_rot` is preserved when pasting onto
/// a footprint at a different orientation, matching `pad.cpp:2938-2947`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PadSettings {
    pub(crate) pad: Sexpr,
    pub(crate) src_fp_rot: f64,
}

/// Child keys that belong to a specific pad instance and must NEVER be overwritten by
/// `ImportSettingsFrom` (`pad.cpp:2916-2995`, `pcb_io_kicad_sexpr.cpp:2194-2240`).
/// All other children on the source pad (including `backdrill`, `tertiary_drill`,
/// `front_post_machining`, `back_post_machining`, `teardrops`, `padstack`, etc.) are transferred.
const INSTANCE_KEYS: &[&str] = &[
    "at",
    "net",
    "pinfunction",
    "pintype",
    "die_length",
    "die_delay",
    "sim_electrical_type",
    "uuid",
    "tstamp",
    "locked",
];

fn parse_rot(node: &Sexpr) -> f64 {
    node.at(&["transform", "rotate"])
        .and_then(|r| r.num(0))
        .or_else(|| node.get("at")?.num(2))
        .unwrap_or(0.0)
}

fn norm_deg(deg: f64) -> f64 {
    let mut d = deg % 360.0;
    if d <= -180.0 {
        d += 360.0;
    } else if d > 180.0 {
        d -= 360.0;
    }
    if d.abs() < 1e-9 { 0.0 } else { d }
}

fn is_no_drill_type(pad_type: &str) -> bool {
    matches!(pad_type, "smd" | "connect" | "non_component")
}

/// KiCad `PAD::IsAperturePad()` (`pad.h:589-592`): a pad with no copper layer in `(layers ...)`.
fn is_aperture_pad(pad: &Sexpr) -> bool {
    let Some(layers) = pad.get("layers") else {
        return false;
    };
    !layers.items().iter().skip(1).any(|c| c.text().ends_with(".Cu"))
}

/// KiCad `PAD::CanHaveNumber()` (`pad.cpp:536-546`).
fn can_have_number(pad: &Sexpr) -> bool {
    pad.arg(1) != "np_thru_hole" && !is_aperture_pad(pad)
}

/// Strip hole diameter/oval args from a `(drill ...)` node on SMD/CONN/non-component pads,
/// while preserving any `(offset x y)` copper-offset child (`pcb_io_kicad_sexpr.cpp:2181-2187`).
fn strip_drill_hole_keep_offset(drill: &Sexpr) -> Option<Sexpr> {
    let offset = drill.get("offset")?.clone();
    Some(list("drill", [offset]))
}

fn strip_padstack_drills(padstack: &Sexpr) -> Sexpr {
    let mut copy = padstack.clone();
    copy.items_mut().retain(|c| c.key() != "drill");
    copy
}

/// Apply `src` pad settings onto `dest_pad` (on a footprint rotated by `dest_fp_rot`), preserving
/// `dest_pad`'s identity (`number` unless `np_thru_hole`, position `x, y`, `net`, `pinfunction`,
/// `pintype`, `die_length`, `die_delay`, `uuid`, `tstamp`, `locked`) and updating its rotation
/// to `dest_fp_rot + (src_pad_rot - src_fp_rot)` (`pad.cpp:2916-2995`).
pub(crate) fn apply_pad_settings(dest_pad: &Sexpr, dest_fp_rot: f64, src: &PadSettings) -> R<Sexpr> {
    if dest_pad.key() != "pad" || src.pad.key() != "pad" {
        return Err("Pad Settings: expected pad nodes".into());
    }
    let src_type = src.pad.arg(1);
    let src_shape = src.pad.arg(2);
    if src_type.is_empty() || src_shape.is_empty() {
        return Err("Pad Settings: source pad is missing type or shape".into());
    }

    // Pad number: preserved unless `!CanHaveNumber()` (`np_thru_hole` or aperture pad, `pad.cpp:536-546,2928`).
    let dest_num = if !can_have_number(&src.pad) {
        String::new()
    } else {
        dest_pad.arg(0)
    };

    // Preserve destination (x, y) and apply relative rotation.
    let dest_at = dest_pad
        .get("at")
        .ok_or("Pad Settings: destination pad has no (at ...)")?;
    let x = dest_at
        .items()
        .get(1)
        .and_then(|v| v.text().parse::<f64>().ok())
        .unwrap_or(0.0);
    let y = dest_at
        .items()
        .get(2)
        .and_then(|v| v.text().parse::<f64>().ok())
        .unwrap_or(0.0);
    let rel_rot = parse_rot(&src.pad) - src.src_fp_rot;
    let new_rot = norm_deg(dest_fp_rot + rel_rot);
    let new_at = if new_rot == 0.0 {
        list("at", [num(x), num(y)])
    } else {
        list("at", [num(x), num(y), num(new_rot)])
    };

    let mut children = Vec::new();
    children.push(quote(&dest_num));
    children.push(atom(&src_type));
    children.push(atom(&src_shape));
    children.push(new_at);

    // Transfer all non-instance children from source pad (preserving backdrill, tertiary_drill,
    // front_post_machining, back_post_machining, teardrops, padstack, etc.).
    for child in src.pad.items().iter().skip(4) {
        let k = child.key();
        if INSTANCE_KEYS.contains(&k) {
            continue;
        }
        if k == "drill" && is_no_drill_type(&src_type) {
            if let Some(offset_only) = strip_drill_hole_keep_offset(child) {
                children.push(offset_only);
            }
            continue;
        }
        if k == "padstack" && is_no_drill_type(&src_type) {
            children.push(strip_padstack_drills(child));
            continue;
        }
        if k == "size" && src_shape == "circle" {
            // Ensure circles stay circular (`pad.cpp:2954`).
            let w = child
                .items()
                .get(1)
                .and_then(|v| v.text().parse::<f64>().ok())
                .unwrap_or(1.0);
            children.push(list("size", [num(w), num(w)]));
        } else {
            children.push(child.clone());
        }
    }

    // Re-attach preserved instance children from destination pad (skipping `at`, already emitted).
    for child in dest_pad.items().iter().skip(4) {
        let k = child.key();
        if k != "at" && INSTANCE_KEYS.contains(&k) {
            children.push(child.clone());
        }
    }

    Ok(list("pad", children))
}

/// Filter options for `PushPadSettings` (`pad_tool.cpp:552-630`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PushPadFilter {
    pub(crate) same_footprints: bool,
    pub(crate) match_shape: bool,
    pub(crate) match_size: bool,
    pub(crate) match_orient: bool,
    pub(crate) match_layers: bool,
    pub(crate) match_type: bool,
}

impl PushPadFilter {
    /// KiCad 17.4 `DIALOG_PUSH_PAD_PROPERTIES_BASE` (`dialog_push_pad_properties_base.cpp:26-42`):
    /// all five filter checkboxes default to ON, scoped to the current footprint.
    pub(crate) const fn kicad_default() -> Self {
        Self {
            same_footprints: false,
            match_shape: true,
            match_size: true,
            match_orient: true,
            match_layers: true,
            match_type: true,
        }
    }
}

fn pad_size_xy(pad: &Sexpr) -> Option<(f64, f64)> {
    let s = pad.get("size")?;
    let w = s.items().get(1)?.text().parse::<f64>().ok()?;
    let h = s.items().get(2)?.text().parse::<f64>().ok()?;
    Some((w, h))
}

fn expand_layer_token(tok: &str, out: &mut std::collections::BTreeSet<String>) {
    match tok {
        "F&B.Cu" => {
            out.insert("F.Cu".into());
            out.insert("B.Cu".into());
        }
        "*.Cu" => {
            out.insert("F.Cu".into());
            out.insert("B.Cu".into());
            for i in 1..=30 {
                out.insert(format!("In{i}.Cu"));
            }
        }
        "*In.Cu" => {
            for i in 1..=30 {
                out.insert(format!("In{i}.Cu"));
            }
        }
        "*.Mask" => {
            out.insert("F.Mask".into());
            out.insert("B.Mask".into());
        }
        "*.Paste" => {
            out.insert("F.Paste".into());
            out.insert("B.Paste".into());
        }
        "*.SilkS" | "*.Silkscreen" => {
            out.insert("F.SilkS".into());
            out.insert("B.SilkS".into());
        }
        "F.Silkscreen" => {
            out.insert("F.SilkS".into());
        }
        "B.Silkscreen" => {
            out.insert("B.SilkS".into());
        }
        "*.Fab" => {
            out.insert("F.Fab".into());
            out.insert("B.Fab".into());
        }
        "*.CrtYd" => {
            out.insert("F.CrtYd".into());
            out.insert("B.CrtYd".into());
        }
        "*.Adhes" => {
            out.insert("F.Adhes".into());
            out.insert("B.Adhes".into());
        }
        other => {
            out.insert(other.into());
        }
    }
}

fn pad_layers_set(pad: &Sexpr) -> std::collections::BTreeSet<String> {
    let mut out = std::collections::BTreeSet::new();
    if let Some(l) = pad.get("layers") {
        for c in l.items().iter().skip(1) {
            expand_layer_token(&c.text(), &mut out);
        }
    }
    out
}

fn is_inner_cu_layer(layer: &str) -> bool {
    layer == "Inner" || (layer.starts_with("In") && layer.ends_with(".Cu"))
}

fn pad_unique_layers(pad: &Sexpr) -> Vec<String> {
    let mut layers = Vec::new();
    if let Some(ps) = pad.get("padstack") {
        for l in ps.all("layer") {
            let name = l.arg(0);
            if !name.is_empty() && !layers.contains(&name) {
                layers.push(name);
            }
        }
    }
    layers
}

fn pad_comparison_layers(src: &Sexpr, cand: &Sexpr) -> Vec<String> {
    let mut raw = pad_unique_layers(src);
    for l in pad_unique_layers(cand) {
        if !raw.contains(&l) {
            raw.push(l);
        }
    }
    let has_concrete_inner = raw.iter().any(|l| l != "Inner" && is_inner_cu_layer(l));
    let mut out = Vec::new();
    for l in raw {
        if l == "Inner" {
            if !has_concrete_inner && !out.iter().any(|x| x == "In1.Cu") {
                out.push("In1.Cu".into());
            }
        } else if !out.contains(&l) {
            out.push(l);
        }
    }
    out
}

fn pad_shape_on_layer(pad: &Sexpr, layer: &str) -> String {
    if let Some(ps) = pad.get("padstack") {
        for l in ps.all("layer") {
            if l.arg(0) == layer
                && let Some(sh) = l.get("shape")
            {
                return sh.arg(0);
            }
        }
        if is_inner_cu_layer(layer) {
            for l in ps.all("layer") {
                if l.arg(0) == "Inner"
                    && let Some(sh) = l.get("shape")
                {
                    return sh.arg(0);
                }
            }
        }
    }
    pad.arg(2)
}

fn pad_size_on_layer(pad: &Sexpr, layer: &str) -> Option<(f64, f64)> {
    if let Some(ps) = pad.get("padstack") {
        for l in ps.all("layer") {
            if l.arg(0) == layer
                && let Some(s) = l.get("size")
            {
                let w = s.items().get(1)?.text().parse::<f64>().ok()?;
                let h = s.items().get(2)?.text().parse::<f64>().ok()?;
                return Some((w, h));
            }
        }
        if is_inner_cu_layer(layer) {
            for l in ps.all("layer") {
                if l.arg(0) == "Inner"
                    && let Some(s) = l.get("size")
                {
                    let w = s.items().get(1)?.text().parse::<f64>().ok()?;
                    let h = s.items().get(2)?.text().parse::<f64>().ok()?;
                    return Some((w, h));
                }
            }
        }
    }
    pad_size_xy(pad)
}

fn pad_matches_filter(
    src_pad: &Sexpr,
    src_fp_rot: f64,
    cand_pad: &Sexpr,
    cand_fp_rot: f64,
    filter: PushPadFilter,
) -> bool {
    if filter.match_shape {
        if cand_pad.arg(2) != src_pad.arg(2) {
            return false;
        }
        for l in pad_comparison_layers(src_pad, cand_pad) {
            if pad_shape_on_layer(cand_pad, &l) != pad_shape_on_layer(src_pad, &l) {
                return false;
            }
        }
    }
    if filter.match_type {
        if cand_pad.arg(1) != src_pad.arg(1) {
            return false;
        }
        // Special-case for aperture pads (`pad_tool.cpp:614-618`).
        if src_pad.arg(1) == "connect" && is_aperture_pad(cand_pad) != is_aperture_pad(src_pad) {
            return false;
        }
    }
    if filter.match_size {
        match (pad_size_xy(src_pad), pad_size_xy(cand_pad)) {
            (Some((sw, sh)), Some((cw, ch)))
                if (sw - cw).abs() < 1e-6 && (sh - ch).abs() < 1e-6 => {}
            _ => return false,
        }
        for l in pad_comparison_layers(src_pad, cand_pad) {
            match (pad_size_on_layer(src_pad, &l), pad_size_on_layer(cand_pad, &l)) {
                (Some((sw, sh)), Some((cw, ch)))
                    if (sw - cw).abs() < 1e-6 && (sh - ch).abs() < 1e-6 => {}
                _ => return false,
            }
        }
    }
    if filter.match_orient {
        let s_rel = norm_deg(parse_rot(src_pad) - src_fp_rot);
        let c_rel = norm_deg(parse_rot(cand_pad) - cand_fp_rot);
        if (s_rel - c_rel).abs() > 1e-6 {
            return false;
        }
    }
    if filter.match_layers && pad_layers_set(src_pad) != pad_layers_set(cand_pad) {
        return false;
    }
    true
}

/// Pure planner for `ApplyPadSettings`: given footprints and the set of pad UUIDs to update,
/// returns the updated footprint S-expressions and the count of pads updated.
#[cfg(test)]
pub(crate) fn plan_apply_pad_settings(
    footprints: &[Sexpr],
    target_pad_uuids: &[String],
    src: &PadSettings,
) -> R<(Vec<Sexpr>, usize)> {
    if target_pad_uuids.is_empty() {
        return Err("Apply Pad Settings: select at least one pad".into());
    }
    let mut updated_fps = Vec::new();
    let mut count = 0usize;
    for fp in footprints {
        let fp_rot = parse_rot(fp);
        let mut copy = fp.clone();
        let mut changed = false;
        for child in copy.items_mut().iter_mut() {
            if child.key() == "pad" {
                let uuid = child.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
                if target_pad_uuids.iter().any(|want| want == &uuid) {
                    let next = apply_pad_settings(child, fp_rot, src)?;
                    if next != *child {
                        *child = next;
                        changed = true;
                    }
                    count += 1;
                }
            }
        }
        if changed {
            updated_fps.push(copy);
        }
    }
    Ok((updated_fps, count))
}

/// Pure planner for `PushPadSettings` (`pad_tool.cpp:552-630`): pushes `src_pad_uuid` on
/// `src_fp_uuid` to all matching pads in the same footprint (and, when `filter.same_footprints`
/// is true, all other footprints sharing the same library FPID `fp.arg(0)`).
pub(crate) fn plan_push_pad_settings(
    footprints: &[Sexpr],
    src_fp_uuid: &str,
    src_pad_uuid: &str,
    filter: PushPadFilter,
) -> R<(Vec<Sexpr>, usize)> {
    let src_fp = footprints
        .iter()
        .find(|fp| fp.get("uuid").is_some_and(|u| u.arg(0) == src_fp_uuid))
        .ok_or("Push Pad Settings: source footprint not found")?;
    let src_pad = src_fp
        .all("pad")
        .find(|p| p.get("uuid").is_some_and(|u| u.arg(0) == src_pad_uuid))
        .ok_or("Push Pad Settings: source pad not found")?;
    let src_fpid = src_fp.arg(0);
    let src_fp_rot = parse_rot(src_fp);
    let settings = PadSettings {
        pad: src_pad.clone(),
        src_fp_rot,
    };

    let mut updated_fps = Vec::new();
    let mut count = 0usize;
    for fp in footprints {
        let fp_uuid = fp.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
        let is_src_fp = fp_uuid == src_fp_uuid;
        if !filter.same_footprints && !is_src_fp {
            continue;
        }
        if fp.arg(0) != src_fpid {
            continue;
        }
        let fp_rot = parse_rot(fp);
        let mut copy = fp.clone();
        let mut changed = false;
        for child in copy.items_mut().iter_mut() {
            if child.key() != "pad" {
                continue;
            }
            let cand_uuid = child.get("uuid").map(|u| u.arg(0)).unwrap_or_default();
            if is_src_fp && cand_uuid == src_pad_uuid {
                continue;
            }
            if !pad_matches_filter(src_pad, src_fp_rot, child, fp_rot, filter) {
                continue;
            }
            let next = apply_pad_settings(child, fp_rot, &settings)?;
            if next != *child {
                *child = next;
                changed = true;
                count += 1;
            }
        }
        if changed {
            updated_fps.push(copy);
        }
    }
    Ok((updated_fps, count))
}

impl Doc {
    /// Extract `PadSettings` for a synthetic pad ID (`pad_id`).
    pub(super) fn copy_pad_settings(&mut self, pad_id: u64) -> R<PadSettings> {
        let (_, place, fp) = self.pad_in_file(self.piece_at(pad_id)?)?;
        let pad = fp
            .all("pad")
            .nth(place)
            .ok_or("Copy Pad Settings: pad not found in footprint")?
            .clone();
        Ok(PadSettings {
            pad,
            src_fp_rot: parse_rot(&fp),
        })
    }

    /// Apply previously copied `PadSettings` to the selected pad IDs in a single undo step.
    pub(super) fn apply_pad_settings_to(
        &mut self,
        actor: &str,
        pad_ids: &[u64],
        src: &PadSettings,
    ) -> R<usize> {
        let mut by_fp: Vec<(u64, Sexpr, Vec<usize>)> = Vec::new();
        for &pid in pad_ids {
            let Ok((fp_id, place, fp)) = self.piece_at(pid).and_then(|i| self.pad_in_file(i)) else {
                continue;
            };
            if let Some((_, _, places)) = by_fp.iter_mut().find(|(id, _, _)| *id == fp_id) {
                if !places.contains(&place) {
                    places.push(place);
                }
            } else {
                by_fp.push((fp_id, fp, vec![place]));
            }
        }
        if by_fp.is_empty() {
            return Err("Apply Pad Settings: select at least one pad".into());
        }
        let mut put = Vec::new();
        let mut count = 0usize;
        for (_, fp, places) in by_fp {
            let fp_rot = parse_rot(&fp);
            let mut copy = fp.clone();
            let mut changed = false;
            let mut pad_idx = 0usize;
            for child in copy.items_mut().iter_mut() {
                if child.key() == "pad" {
                    if places.contains(&pad_idx) {
                        let next = apply_pad_settings(child, fp_rot, src)?;
                        if next != *child {
                            *child = next;
                            changed = true;
                        }
                        count += 1;
                    }
                    pad_idx += 1;
                }
            }
            if changed {
                put.push(copy);
            }
        }
        if !put.is_empty() {
            let batch = Batch { put, ..Batch::default() };
            self.commit_batch(actor, "Apply Pad Settings", batch)?;
        }
        Ok(count)
    }

    /// Push settings from `pad_id` to matching pads on the same footprint (and optionally all
    /// footprints with the same FPID when `filter.same_footprints` is true).
    pub(super) fn push_pad_settings_from(
        &mut self,
        actor: &str,
        pad_id: u64,
        filter: PushPadFilter,
    ) -> R<usize> {
        let (_, src_place, src_fp) = self.pad_in_file(self.piece_at(pad_id)?)?;
        let src_fp_uuid = src_fp
            .get("uuid")
            .map(|u| u.arg(0))
            .ok_or("Push Pad Settings: source footprint has no uuid")?;
        let src_pad_uuid = src_fp
            .all("pad")
            .nth(src_place)
            .and_then(|p| p.get("uuid").map(|u| u.arg(0)))
            .ok_or("Push Pad Settings: source pad has no uuid")?;

        let mut fps = Vec::new();
        if filter.same_footprints {
            for &t in &self.items {
                if t.kind == KB_ITEM_FOOTPRINT && t.parent == KB_NONE {
                    fps.push(self.expression(t)?);
                }
            }
        } else {
            fps.push(src_fp);
        }

        let (put, count) = plan_push_pad_settings(&fps, &src_fp_uuid, &src_pad_uuid, filter)?;
        if !put.is_empty() {
            let batch = Batch { put, ..Batch::default() };
            self.commit_batch(actor, "Push Pad Settings", batch)?;
        }
        Ok(count)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    #[test]
    fn apply_pad_settings_copies_properties_and_preserves_identity_and_relative_rotation() {
        // Source footprint rotated 90°, pad rotated 135° => relative rotation +45°.
        let src_pad = parse(
            r#"(pad "1" smd roundrect (at 0 0 135) (size 1.6 0.9) (layers "F.Cu" "F.Paste" "F.Mask") (roundrect_rratio 0.25) (clearance 0.2) (solder_mask_margin 0.05) (net 1 "SIG_A") (die_length 1.2) (uuid "src-uuid"))"#,
        )
        .unwrap();
        let settings = PadSettings { pad: src_pad, src_fp_rot: 90.0 };

        // Dest footprint rotated 180°, pad "2" at (2.5, -1.0) with its own net, pinfunction, die_length, uuid, locked.
        let dest_pad = parse(
            r#"(pad "2" thru_hole circle (at 2.5 -1 0) (size 2 2) (drill 1.0) (layers "*.Cu" "*.Mask") (net 2 "SIG_B") (pinfunction "IN") (pintype "input") (die_length 0.5) (locked yes) (uuid "dst-uuid"))"#,
        )
        .unwrap();

        let out = apply_pad_settings(&dest_pad, 180.0, &settings).unwrap();
        // Identity preserved: number "2", position (2.5, -1), net SIG_B, pinfunction, pintype, die_length 0.5, locked, uuid.
        assert_eq!(out.arg(0), "2");
        assert_eq!(out.arg(1), "smd");
        assert_eq!(out.arg(2), "roundrect");
        let at = out.get("at").unwrap();
        assert_eq!(at.arg(0), "2.5");
        assert_eq!(at.arg(1), "-1");
        // Relative +45° + dest_fp_rot 180° = 225° -> normalized -135°.
        assert_eq!(at.arg(2), "-135");
        assert_eq!(out.get("net").unwrap().arg(1), "SIG_B");
        assert_eq!(out.get("pinfunction").unwrap().arg(0), "IN");
        assert_eq!(out.get("die_length").unwrap().arg(0), "0.5");
        assert_eq!(out.get("locked").unwrap().arg(0), "yes");
        assert_eq!(out.get("uuid").unwrap().arg(0), "dst-uuid");
        // Settings copied and drill stripped for SMD.
        assert!(out.get("drill").is_none());
        assert_eq!(out.get("size").unwrap().arg(0), "1.6");
        assert_eq!(out.get("size").unwrap().arg(1), "0.9");
        assert_eq!(out.get("roundrect_rratio").unwrap().arg(0), "0.25");
        assert_eq!(out.get("clearance").unwrap().arg(0), "0.2");
        assert_eq!(out.get("solder_mask_margin").unwrap().arg(0), "0.05");
    }

    #[test]
    fn apply_np_thru_hole_clears_pad_number_and_circle_forces_equal_size() {
        let src_npth = parse(
            r#"(pad "" np_thru_hole circle (at 0 0) (size 3.2 2.0) (drill 3.2) (layers "*.Cu" "*.Mask") (uuid "npth-src"))"#,
        )
        .unwrap();
        let settings = PadSettings { pad: src_npth, src_fp_rot: 0.0 };
        let dest = parse(
            r#"(pad "7" smd rect (at 5 5) (size 1 1) (layers "F.Cu") (uuid "dst-7"))"#,
        )
        .unwrap();
        let out = apply_pad_settings(&dest, 0.0, &settings).unwrap();
        assert_eq!(out.arg(0), "");
        assert_eq!(out.arg(1), "np_thru_hole");
        assert_eq!(out.arg(2), "circle");
        assert_eq!(out.get("size").unwrap().arg(0), "3.2");
        assert_eq!(out.get("size").unwrap().arg(1), "3.2");
        assert_eq!(out.get("drill").unwrap().arg(0), "3.2");
    }

    #[test]
    fn push_pad_settings_respects_same_footprint_and_filters() {
        let fp1 = parse(
            r#"(footprint "R_0603" (at 10 10 0) (uuid "fp-1")
                (pad "1" smd roundrect (at -0.8 0) (size 1.0 0.9) (layers "F.Cu" "F.Paste" "F.Mask") (roundrect_rratio 0.2) (uuid "p-1"))
                (pad "2" smd rect (at 0.8 0) (size 0.8 0.8) (layers "F.Cu" "F.Paste" "F.Mask") (uuid "p-2"))
            )"#,
        )
        .unwrap();
        let fp2 = parse(
            r#"(footprint "R_0603" (at 20 10 90) (uuid "fp-2")
                (pad "1" smd roundrect (at -0.8 0 90) (size 0.8 0.8) (layers "F.Cu" "F.Paste" "F.Mask") (uuid "p-3"))
            )"#,
        )
        .unwrap();
        let fp3 = parse(
            r#"(footprint "C_0402" (at 30 10 0) (uuid "fp-3")
                (pad "1" smd roundrect (at 0 0) (size 0.5 0.5) (layers "F.Cu") (uuid "p-4"))
            )"#,
        )
        .unwrap();

        // Push to current footprint only (no filters): updates p-2 only.
        let (put, n) = plan_push_pad_settings(&[fp1.clone(), fp2.clone(), fp3.clone()], "fp-1", "p-1", PushPadFilter::default()).unwrap();
        assert_eq!(n, 1);
        assert_eq!(put.len(), 1);
        assert_eq!(put[0].get("uuid").unwrap().arg(0), "fp-1");

        // Push to all same-FPID footprints with match_shape=true: skips p-2 (rect), updates p-3 (roundrect on R_0603), skips fp-3 (C_0402).
        let filter = PushPadFilter {
            same_footprints: true,
            match_shape: true,
            ..PushPadFilter::default()
        };
        let (put2, n2) = plan_push_pad_settings(&[fp1, fp2, fp3], "fp-1", "p-1", filter).unwrap();
        assert_eq!(n2, 1);
        assert_eq!(put2.len(), 1);
        assert_eq!(put2[0].get("uuid").unwrap().arg(0), "fp-2");
        let p3 = put2[0].all("pad").next().unwrap();
        assert_eq!(p3.get("size").unwrap().arg(0), "1.0");
        assert_eq!(p3.get("size").unwrap().arg(1), "0.9");
        assert_eq!(p3.get("at").unwrap().arg(2), "90");
    }

    #[test]
    fn pad_settings_astra2_controls_orientation_aperture_and_inner_padstack() {
        // 1. Source pad 120° on footprint 90° -> destination footprint 45° gets 75° board orientation.
        let src_pad = parse(
            r#"(pad "1" smd rect (at 0 0 120) (size 1.2 0.8) (layers "F.Cu" "F.Paste" "F.Mask") (teardrops (best_length_ratio 0.5)) (thermal_bridge_width 0.3) (uuid "s1"))"#,
        )
        .unwrap();
        let dest_pad = parse(
            r#"(pad "2" smd rect (at 3 4 0) (size 1 1) (layers "F.Cu") (die_length 0.7) (die_delay 12) (uuid "d1"))"#,
        )
        .unwrap();
        let out = apply_pad_settings(&dest_pad, 45.0, &PadSettings { pad: src_pad, src_fp_rot: 90.0 }).unwrap();
        assert_eq!(out.get("at").unwrap().arg(2), "75");
        assert_eq!(out.get("die_length").unwrap().arg(0), "0.7");
        assert_eq!(out.get("die_delay").unwrap().arg(0), "12");
        assert!(out.get("teardrops").is_some());
        assert_eq!(out.get("thermal_bridge_width").unwrap().arg(0), "0.3");

        // 2. Aperture pad (no .Cu layers) clears destination pad number, and `match_type` distinguishes
        // CONN aperture vs ordinary CONN.
        let ap_fp = parse(
            r#"(footprint "FID" (at 0 0 0) (uuid "fp-fid")
                (pad "" connect circle (at 0 0) (size 1 1) (layers "F.Mask") (uuid "p-ap"))
                (pad "1" connect circle (at 2 0) (size 1 1) (layers "F.Cu" "F.Mask") (uuid "p-cu"))
            )"#,
        )
        .unwrap();
        let ap_src = PadSettings { pad: ap_fp.all("pad").next().unwrap().clone(), src_fp_rot: 0.0 };
        let applied_ap = apply_pad_settings(ap_fp.all("pad").nth(1).unwrap(), 0.0, &ap_src).unwrap();
        assert_eq!(applied_ap.arg(0), "");
        let (_, n_type) = plan_push_pad_settings(
            &[ap_fp],
            "fp-fid",
            "p-ap",
            PushPadFilter { match_type: true, ..PushPadFilter::default() },
        )
        .unwrap();
        assert_eq!(n_type, 0);

        // 3. Identical outer layers with `front_inner_back` `"Inner"` vs custom `In1.Cu`/`In2.Cu`
        // (matching `pcb_io_kicad_sexpr.cpp:2615-2623`).
        let ps_fp = parse(
            r#"(footprint "DIP" (at 0 0 0) (uuid "fp-dip")
                (pad "1" thru_hole circle (at 0 0) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask")
                    (padstack (mode front_inner_back) (layer "Inner" (shape oval) (size 2.0 1.4))) (uuid "p-a"))
                (pad "2" thru_hole circle (at 2.54 0) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask")
                    (padstack (mode custom) (layer "In1.Cu" (shape circle) (size 1.6 1.6))) (uuid "p-b"))
                (pad "3" thru_hole circle (at 5.08 0) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask")
                    (padstack (mode custom)
                        (layer "In1.Cu" (shape oval) (size 2.0 1.4))
                        (layer "In2.Cu" (shape oval) (size 2.0 1.4)))
                    (clearance 0.25)
                    (uuid "p-c"))
            )"#,
        )
        .unwrap();
        // p-b differs on In1.Cu -> rejected; p-c matches Inner on In1.Cu & In2.Cu -> accepted!
        let (put_sh, n_sh) = plan_push_pad_settings(
            &[ps_fp.clone()],
            "fp-dip",
            "p-a",
            PushPadFilter { match_shape: true, ..PushPadFilter::default() },
        )
        .unwrap();
        assert_eq!(n_sh, 1);
        assert!(put_sh[0].all("pad").nth(2).unwrap().get("clearance").is_none());
        let (_, n_sz) = plan_push_pad_settings(
            &[ps_fp],
            "fp-dip",
            "p-a",
            PushPadFilter { match_size: true, ..PushPadFilter::default() },
        )
        .unwrap();
        assert_eq!(n_sz, 1);

        // 3b. Layer wildcard expansion: `"F&B.Cu" "*.Mask"` matches `"F.Cu" "B.Cu" "F.Mask" "B.Mask"`,
        // and `"*In.Cu" "F&B.Cu"` matches `"*.Cu"` (`pcb_io_kicad_sexpr_parser.cpp:130-134`).
        let lay_fp = parse(
            r#"(footprint "TH" (at 0 0 0) (uuid "fp-lay")
                (pad "1" thru_hole circle (at 0 0) (size 2.0 2.0) (drill 1.0) (layers "F&B.Cu" "*.Mask") (uuid "p-l1"))
                (pad "2" thru_hole circle (at 2.54 0) (size 1.5 1.5) (drill 0.8) (layers "F.Cu" "B.Cu" "F.Mask" "B.Mask") (uuid "p-l2"))
                (pad "3" thru_hole circle (at 5.08 0) (size 2.0 2.0) (drill 1.0) (layers "*.Cu") (uuid "p-l3"))
                (pad "4" thru_hole circle (at 7.62 0) (size 1.5 1.5) (drill 0.8) (layers "*In.Cu" "F&B.Cu") (uuid "p-l4"))
            )"#,
        )
        .unwrap();
        let (_, n_lay) = plan_push_pad_settings(
            &[lay_fp.clone()],
            "fp-lay",
            "p-l1",
            PushPadFilter { match_layers: true, ..PushPadFilter::default() },
        )
        .unwrap();
        assert_eq!(n_lay, 1);
        let (_, n_in) = plan_push_pad_settings(
            &[lay_fp],
            "fp-lay",
            "p-l3",
            PushPadFilter { match_layers: true, ..PushPadFilter::default() },
        )
        .unwrap();
        assert_eq!(n_in, 1);

        // 3c. KiCad default filters (all five ON): pushing an SMD signal pad on a connector with
        // two NPTH mounting holes leaves both holes untouched with their drills intact.
        let conn_fp = parse(
            r#"(footprint "USB_C" (at 0 0 0) (uuid "fp-usb")
                (pad "1" smd roundrect (at -1 0) (size 0.3 1.0) (layers "F.Cu" "F.Paste" "F.Mask") (clearance 0.15) (uuid "p-sig1"))
                (pad "2" smd roundrect (at -0.5 0) (size 0.3 1.0) (layers "F.Cu" "F.Paste" "F.Mask") (uuid "p-sig2"))
                (pad "" np_thru_hole circle (at -3 0) (size 1.2 1.2) (drill 1.2) (layers "*.Cu" "*.Mask") (uuid "p-mh1"))
                (pad "" np_thru_hole circle (at 3 0) (size 1.2 1.2) (drill 1.2) (layers "*.Cu" "*.Mask") (uuid "p-mh2"))
            )"#,
        )
        .unwrap();
        let (put_conn, n_conn) = plan_push_pad_settings(
            &[conn_fp],
            "fp-usb",
            "p-sig1",
            PushPadFilter::kicad_default(),
        )
        .unwrap();
        assert_eq!(n_conn, 1);
        let pads_after: Vec<_> = put_conn[0].all("pad").collect();
        assert_eq!(pads_after[1].get("clearance").unwrap().arg(0), "0.15");
        assert_eq!(pads_after[2].arg(1), "np_thru_hole");
        assert_eq!(pads_after[2].get("drill").unwrap().arg(0), "1.2");
        assert_eq!(pads_after[3].arg(1), "np_thru_hole");
        assert_eq!(pads_after[3].get("drill").unwrap().arg(0), "1.2");

        // 4. KiCad 17.4 `(transform (translate ...) (rotate R))` footprints, SMD `(drill (offset ...))`,
        // destination `sim_electrical_type`, and PTH `backdrill`/`tertiary_drill`/`front/back_post_machining`.
        let fp_src_t = parse(
            r#"(footprint "SMD_T" (transform (translate 10 10) (rotate 90)) (uuid "fp-st")
                (pad "1" smd rect (at 0 0 120) (size 1.2 0.8) (drill (offset 0.3 0)) (layers "F.Cu") (uuid "p-st"))
            )"#,
        )
        .unwrap();
        let fp_dst_t = parse(
            r#"(footprint "SMD_T" (transform (translate 20 10) (rotate 45)) (uuid "fp-dt")
                (pad "2" smd rect (at 1 2 0) (size 1 1) (layers "F.Cu") (sim_electrical_type input) (uuid "p-dt"))
            )"#,
        )
        .unwrap();
        let (put_t, n_t) = plan_push_pad_settings(
            &[fp_src_t, fp_dst_t],
            "fp-st",
            "p-st",
            PushPadFilter { same_footprints: true, ..PushPadFilter::default() },
        )
        .unwrap();
        assert_eq!(n_t, 1);
        let p_dt = put_t[0].all("pad").next().unwrap();
        assert_eq!(p_dt.get("at").unwrap().arg(2), "75");
        let drill_off = p_dt.get("drill").unwrap().get("offset").unwrap();
        assert_eq!(drill_off.arg(0), "0.3");
        assert_eq!(drill_off.arg(1), "0");
        assert_eq!(p_dt.get("sim_electrical_type").unwrap().arg(0), "input");

        // PTH advanced drill/post-machining fields transfer cleanly without being dropped.
        let pth_src = parse(
            r#"(pad "1" thru_hole circle (at 0 0) (size 1.6 1.6) (drill 0.8) (layers "*.Cu" "*.Mask")
                (backdrill (size 1.2) (layers "B.Cu" "In2.Cu"))
                (tertiary_drill (diameter 0.5))
                (front_post_machining (depth 0.4))
                (back_post_machining (depth 0.3))
                (uuid "pth-s"))"#,
        )
        .unwrap();
        let pth_dst = parse(
            r#"(pad "2" thru_hole circle (at 2 0) (size 1 1) (drill 0.5) (layers "*.Cu") (sim_electrical_type passive) (uuid "pth-d"))"#,
        )
        .unwrap();
        let pth_out = apply_pad_settings(&pth_dst, 0.0, &PadSettings { pad: pth_src, src_fp_rot: 0.0 }).unwrap();
        assert!(pth_out.get("backdrill").is_some());
        assert!(pth_out.get("tertiary_drill").is_some());
        assert!(pth_out.get("front_post_machining").is_some());
        assert!(pth_out.get("back_post_machining").is_some());
        assert_eq!(pth_out.get("sim_electrical_type").unwrap().arg(0), "passive");
    }
}
