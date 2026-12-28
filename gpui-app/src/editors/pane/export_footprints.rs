//! KiCad's Export Footprints (`pcbnew.EditorControl.exportFootprints`,
//! `board_editor_control.cpp:561`, `footprint_libraries_utils.cpp:691-780`,
//! `pcb_io_kicad_sexpr.cpp:4377-4400`):
//! normalizes each board `(footprint ...)` / legacy `(module ...)` to front-side 0° local
//! geometry, resets `Reference` to `"REF**"`, strips top-level board-instance metadata and
//! pad/zone nets (while preserving internal child UUIDs for internal groups/constraints),
//! un-transforms footprint-embedded zone polygons & arcs, and writes `<name>.kicad_mod` files
//! into a `.pretty` library folder (in board order, last wins on colliding item names).
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, num, quote};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Extract the bare footprint item name from `"Lib:Name"` or `"Name"`, rejecting path traversal
/// or invalid filename characters.
pub(super) fn footprint_item_name(raw_id: &str) -> Option<&str> {
    let item = raw_id
        .rsplit_once(':')
        .map_or(raw_id, |(_, name)| name)
        .trim();
    if item.is_empty() || item == "." || item == ".." {
        return None;
    }
    if item
        .chars()
        .any(|c| matches!(c, '/' | '\\' | '\0' | '<' | '>' | ':' | '"' | '|' | '?' | '*'))
    {
        return None;
    }
    Some(item)
}

fn footprint_pose(fp: &Sexpr) -> ([f64; 2], f64) {
    if let Some(t) = fp.get("transform") {
        let origin = t
            .get("translate")
            .map(|tr| [tr.num(0).unwrap_or(0.0), tr.num(1).unwrap_or(0.0)])
            .unwrap_or([0.0, 0.0]);
        let angle = t
            .get("rotate")
            .and_then(|r| r.num(0))
            .unwrap_or(0.0);
        return (origin, angle);
    }
    fp.get("at")
        .map(|at| {
            (
                [at.num(0).unwrap_or(0.0), at.num(1).unwrap_or(0.0)],
                at.num(2).unwrap_or(0.0),
            )
        })
        .unwrap_or(([0.0, 0.0], 0.0))
}

fn norm_angle(mut a: f64) -> f64 {
    a %= 360.0;
    if a < 0.0 {
        a += 360.0;
    }
    if a.abs() < 1e-9 || (360.0 - a).abs() < 1e-9 {
        0.0
    } else {
        a
    }
}

fn flip_layer_name(name: &str) -> String {
    if let Some(rest) = name.strip_prefix("F.") {
        format!("B.{rest}")
    } else if let Some(rest) = name.strip_prefix("B.") {
        format!("F.{rest}")
    } else {
        name.to_owned()
    }
}

fn flip_layers_in_node(node: &mut Sexpr) {
    match node.key() {
        "layer" => {
            if node.items().len() >= 2 {
                let flipped = flip_layer_name(&node.arg(0));
                node.items_mut()[1] = quote(&flipped);
            }
            return;
        }
        "layers" => {
            for item in node.items_mut().iter_mut().skip(1) {
                let raw = item.text();
                if !raw.is_empty() {
                    let flipped = flip_layer_name(&raw);
                    *item = quote(&flipped);
                }
            }
            return;
        }
        _ => {}
    }
    if let Sexpr::List(items) = node {
        for child in items.iter_mut().skip(1) {
            flip_layers_in_node(child);
        }
    }
}

/// Adjust the angle in `(at x y [angle])` by `f`, omitting `0` when the result is zero.
fn map_at_angle(node: &mut Sexpr, f: impl Fn(f64) -> f64) {
    let Some(at) = node.get_mut("at") else {
        return;
    };
    let x = at.num(0).unwrap_or(0.0);
    let y = at.num(1).unwrap_or(0.0);
    let a = norm_angle(f(at.num(2).unwrap_or(0.0)));
    let unlocked = at.items().iter().skip(3).any(|c| c.text() == "unlocked");
    let mut v = vec![num(x), num(y)];
    if a != 0.0 {
        v.push(num(a));
    }
    if unlocked {
        v.push(atom("unlocked"));
    }
    *at = list("at", v);
}

/// Negate Y coordinates in local geometry nodes (`at`, `start`, `mid`, `end`, `center`, `xy`, `offset`).
fn mirror_local_y(node: &mut Sexpr) {
    match node.key() {
        "at" | "start" | "mid" | "end" | "center" | "xy" | "offset" => {
            let items = node.items_mut();
            if items.len() >= 3 {
                if let Ok(y) = items[2].text().parse::<f64>() {
                    items[2] = num(if y == 0.0 { 0.0 } else { -y });
                }
            }
            return;
        }
        _ => {}
    }
    if let Sexpr::List(items) = node {
        for child in items.iter_mut().skip(1) {
            mirror_local_y(child);
        }
    }
}

/// Toggle `mirror` inside `(effects (justify ...))` on `property` / `fp_text` / `fp_text_box`.
fn toggle_text_mirror(node: &mut Sexpr) {
    let Some(effects) = node.get_mut("effects") else {
        return;
    };
    if let Some(justify) = effects.get_mut("justify") {
        let had_mirror = justify
            .items()
            .iter()
            .skip(1)
            .any(|c| c.text() == "mirror");
        if had_mirror {
            justify.items_mut().retain(|c| c.text() != "mirror");
            if justify.items().len() <= 1 {
                effects.items_mut().retain(|c| c.key() != "justify");
            }
        } else {
            justify.items_mut().push(atom("mirror"));
        }
    } else {
        effects
            .items_mut()
            .push(list("justify", [atom("mirror")]));
    }
}

/// Flip pad-specific geometry (`chamfer`, `rect_delta`, `trapezoid_delta`) top-to-bottom.
/// Does NOT touch `offset`, which `mirror_local_y` already mirrors once.
fn flip_pad_details(node: &mut Sexpr) {
    match node.key() {
        "rect_delta" | "trapezoid_delta" => {
            let items = node.items_mut();
            if items.len() >= 3 {
                if let Ok(y) = items[2].text().parse::<f64>() {
                    items[2] = num(if y == 0.0 { 0.0 } else { -y });
                }
            }
            return;
        }
        "chamfer" => {
            let on: std::collections::HashSet<String> =
                node.items().iter().skip(1).map(Sexpr::text).collect();
            let v = node.items_mut();
            v.truncate(1);
            for (corner, from) in [
                ("top_left", "bottom_left"),
                ("top_right", "bottom_right"),
                ("bottom_left", "top_left"),
                ("bottom_right", "top_right"),
            ] {
                if on.contains(from) {
                    v.push(atom(corner));
                }
            }
            return;
        }
        _ => {}
    }
    if let Sexpr::List(items) = node {
        for child in items.iter_mut().skip(1) {
            flip_pad_details(child);
        }
    }
}

/// Transform board-coordinate points (`xy`, `start`, `mid`, `end`) inside a footprint-embedded
/// `(zone ...)` (including polygon arcs) into footprint-local 0° coordinates (`rotate(-fp_angle)`
/// after translating by `-fp_pos`).
fn untransform_zone_points(node: &mut Sexpr, origin: [f64; 2], fp_angle_deg: f64) {
    if matches!(node.key(), "xy" | "start" | "mid" | "end") {
        let items = node.items_mut();
        if items.len() >= 3 {
            if let (Ok(x), Ok(y)) = (items[1].text().parse::<f64>(), items[2].text().parse::<f64>()) {
                let dx = x - origin[0];
                let dy = y - origin[1];
                let (lx, ly) = if fp_angle_deg == 0.0 {
                    (dx, dy)
                } else {
                    // KiCad PCB angles are CCW in screen-Y-down, so inverse rotation uses +rad.
                    let rad = fp_angle_deg.to_radians();
                    let (s, c) = rad.sin_cos();
                    (dx * c - dy * s, dx * s + dy * c)
                };
                items[1] = num(if lx.abs() < 1e-9 { 0.0 } else { lx });
                items[2] = num(if ly.abs() < 1e-9 { 0.0 } else { ly });
            }
        }
        return;
    }
    if let Sexpr::List(items) = node {
        for child in items.iter_mut().skip(1) {
            untransform_zone_points(child, origin, fp_angle_deg);
        }
    }
}

/// Convert a board `(footprint ...)` or legacy `(module ...)` into a standalone front-side 0°
/// `.kicad_mod` S-expr (`pcb_io_kicad_sexpr.cpp:4377-4400`, `footprint_libraries_utils.cpp:753-757`).
/// Preserves the board's file version (or a newer per-footprint version, defaulting to `20241229`)
/// so version-dependent parsing (e.g. bold stroke thickness across `20260826`) stays faithful on
/// reopen. Preserves internal child UUIDs so internal `(group ...)` / `(constraint ...)` stay intact.
pub(super) fn footprint_to_library_mod(fp: &Sexpr, board_version: Option<u32>) -> Option<(String, String)> {
    let raw_id = fp.arg(0);
    let item_name = footprint_item_name(&raw_id)?;
    let (origin, fp_angle) = footprint_pose(fp);
    let has_transform = fp.get("transform").is_some();
    let on_back = fp
        .get("layer")
        .is_some_and(|l| l.arg(0).eq_ignore_ascii_case("B.Cu"));
    let fp_version = fp.get("version").and_then(|v| v.arg(0).parse::<u32>().ok());
    let out_version = match (board_version, fp_version) {
        (Some(b), Some(f)) => b.max(f),
        (Some(b), None) => b,
        (None, Some(f)) => f,
        (None, None) => 20241229,
    };

    let mut children = Vec::new();
    children.push(quote(item_name));
    children.push(list("version", [atom(&out_version.to_string())]));
    children.push(list("generator", [quote("kicad_blood")]));

    for child in fp.items().iter().skip(2) {
        match child.key() {
            // Top-level board-instance metadata omitted in standalone `.kicad_mod` library files.
            "at" | "transform" | "uuid" | "tstamp" | "path" | "sheetname" | "sheetfile" | "locked"
            | "placed" | "tedit" | "version" | "generator" | "generator_version" => continue,
            "layer" => {
                let mut layer = child.clone();
                if on_back {
                    flip_layers_in_node(&mut layer);
                }
                children.push(layer);
            }
            "property" => {
                let mut prop = child.clone();
                if prop.arg(0) == "Reference" && prop.items().len() >= 3 {
                    prop.items_mut()[2] = quote("REF**");
                }
                if fp_angle != 0.0 {
                    map_at_angle(&mut prop, |a| a - fp_angle);
                }
                if on_back {
                    flip_layers_in_node(&mut prop);
                    mirror_local_y(&mut prop);
                    map_at_angle(&mut prop, |a| -a);
                    toggle_text_mirror(&mut prop);
                    prop.items_mut().retain(|c| c.key() != "render_cache");
                }
                children.push(prop);
            }
            "fp_text" => {
                let mut text = child.clone();
                if text.arg(0) == "reference" && text.items().len() >= 3 {
                    text.items_mut()[2] = quote("REF**");
                }
                if fp_angle != 0.0 {
                    map_at_angle(&mut text, |a| a - fp_angle);
                }
                if on_back {
                    flip_layers_in_node(&mut text);
                    mirror_local_y(&mut text);
                    map_at_angle(&mut text, |a| -a);
                    toggle_text_mirror(&mut text);
                    text.items_mut().retain(|c| c.key() != "render_cache");
                }
                children.push(text);
            }
            "fp_text_box" => {
                let mut tb = child.clone();
                if fp_angle != 0.0 {
                    if let Some(a) = tb.get_mut("angle") {
                        let v = norm_angle(a.num(0).unwrap_or(0.0) - fp_angle);
                        a.items_mut()[1] = num(v);
                    }
                }
                if on_back {
                    flip_layers_in_node(&mut tb);
                    mirror_local_y(&mut tb);
                    if let Some(a) = tb.get_mut("angle") {
                        let v = norm_angle(-a.num(0).unwrap_or(0.0));
                        a.items_mut()[1] = num(v);
                    }
                    toggle_text_mirror(&mut tb);
                    tb.items_mut().retain(|c| c.key() != "render_cache");
                }
                children.push(tb);
            }
            "pad" => {
                let mut pad = child.clone();
                pad.items_mut().retain(|c| c.key() != "net");
                if fp_angle != 0.0 {
                    map_at_angle(&mut pad, |a| a - fp_angle);
                }
                if on_back {
                    flip_layers_in_node(&mut pad);
                    mirror_local_y(&mut pad);
                    flip_pad_details(&mut pad);
                    map_at_angle(&mut pad, |a| -a);
                }
                children.push(pad);
            }
            "zone" => {
                let mut zone = child.clone();
                zone.items_mut()
                    .retain(|c| !matches!(c.key(), "net" | "net_name" | "filled_polygon"));
                if !has_transform && (origin[0] != 0.0 || origin[1] != 0.0 || fp_angle != 0.0) {
                    untransform_zone_points(&mut zone, origin, fp_angle);
                }
                if on_back {
                    flip_layers_in_node(&mut zone);
                    mirror_local_y(&mut zone);
                }
                children.push(zone);
            }
            _ => {
                let mut other = child.clone();
                if on_back {
                    flip_layers_in_node(&mut other);
                    mirror_local_y(&mut other);
                }
                children.push(other);
            }
        }
    }

    let formatted = list("footprint", children).to_file();
    Some((item_name.to_owned(), formatted))
}

/// Collect all exportable footprints from a board S-expr (`footprint` and legacy `module` in file
/// order; later footprints with the same item name overwrite earlier ones, matching KiCad).
pub(super) fn collect_board_footprints(board: &Sexpr) -> BTreeMap<String, String> {
    let board_version = board.get("version").and_then(|v| v.arg(0).parse::<u32>().ok());
    let mut out = BTreeMap::new();
    for node in board
        .items()
        .iter()
        .filter(|n| matches!(n.key(), "footprint" | "module"))
    {
        if let Some((name, text)) = footprint_to_library_mod(node, board_version) {
            out.insert(name, text);
        }
    }
    out
}

/// Normalize a user-chosen `.pretty` output path (appending `.pretty` if missing, case-insensitive).
pub(super) fn normalize_pretty_dir(path: PathBuf) -> PathBuf {
    let has_pretty = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pretty"));
    if has_pretty {
        path
    } else {
        let mut os = path.into_os_string();
        os.push(".pretty");
        PathBuf::from(os)
    }
}

/// Write collected `.kicad_mod` files into `dest_dir`, creating it if absent.
pub(super) fn write_footprints_to_pretty(
    dest_dir: &Path,
    footprints: &BTreeMap<String, String>,
) -> Result<usize, String> {
    if dest_dir.exists() && !dest_dir.is_dir() {
        return Err(format!(
            "'{}' already exists and is not a folder.",
            dest_dir.display()
        ));
    }
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Cannot create '{}': {e}", dest_dir.display()))?;
    for (name, content) in footprints {
        let file = dest_dir.join(format!("{name}.kicad_mod"));
        fs::write(&file, content)
            .map_err(|e| format!("Cannot write '{}': {e}", file.display()))?;
    }
    Ok(footprints.len())
}

impl KicadBloodPane {
    /// Export all board footprints to a `.pretty` library folder (`pcbnew.EditorControl.exportFootprints`).
    pub(super) fn export_board_footprints(&mut self, cx: &mut Context<Self>) {
        if self.mode() != EditorMode::Pcb {
            self.message = Some("Export Footprints is only available in the PCB editor.".into());
            return;
        }
        let (board_text, board_path) = {
            let Ok(sheet) = self.sheet() else {
                return;
            };
            if sheet.tools.busy() {
                self.message = Some("Finish or cancel the active tool first.".into());
                return;
            }
            if let Err(e) = sheet.doc.turn() {
                self.message = Some(e);
                return;
            }
            let text = match sheet.doc.text() {
                Ok(t) => t,
                Err(e) => {
                    self.message = Some(e);
                    return;
                }
            };
            (text, sheet.doc.path().to_path_buf())
        };

        let parsed = match sexpr::parse(&board_text) {
            Ok(s) => s,
            Err(e) => {
                self.message = Some(format!("Could not parse board: {e}"));
                return;
            }
        };
        let footprints = collect_board_footprints(&parsed);
        if footprints.is_empty() {
            self.message = Some("No footprints to export!".into());
            return;
        }

        let dir = board_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let stem = board_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("board");
        let default_name = format!("{stem}.pretty");
        let prompt = cx.prompt_for_new_path(&dir, Some(&default_name));

        cx.spawn(async move |this, cx| {
            let chosen = match prompt.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) => return,
                Ok(Err(e)) => {
                    let _ = this.update(cx, |this, cx| {
                        this.message = Some(format!("Export Footprints canceled: {e}"));
                        cx.notify();
                    });
                    return;
                }
                Err(_) => return,
            };
            let dest = normalize_pretty_dir(chosen);
            let result = cx
                .background_executor()
                .spawn(async move {
                    let count = write_footprints_to_pretty(&dest, &footprints)?;
                    Ok::<_, String>((count, dest))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((count, dest)) => {
                        this.message = Some(format!(
                            "Exported {count} footprint{} to {}",
                            if count == 1 { "" } else { "s" },
                            dest.display()
                        ));
                    }
                    Err(e) => this.message = Some(e),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn converts_modern_and_legacy_footprints_translating_zone_arcs_and_keeping_internal_uuids() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Resistor_SMD:R_0402" (layer "F.Cu") (uuid "fp-top") (at 10 20)
                    (path "/root/r1") (locked)
                    (property "Reference" "R1" (at 0 -1) (uuid "p-1"))
                    (property "Value" "10k" (at 0 1) (uuid "p-2"))
                    (fp_line (start 0 0) (end 1 0) (layer "F.SilkS") (uuid "line-a"))
                    (group "G" (uuid "grp-1") (members "line-a"))
                    (constraint (uuid "con-1") (member "line-a" start))
                    (pad "1" smd roundrect (at -0.5 0) (size 0.5 0.6) (layers "F.Cu") (net 1 "VCC") (uuid "pad-1"))
                    (zone (net 1) (net_name "VCC") (layer "F.Cu") (uuid "z-1")
                        (polygon (pts (xy 10 20) (arc (start 11 20) (mid 12 21) (end 11 22))))
                        (filled_polygon (layer "F.Cu") (pts (xy 10 20) (xy 12 22)))))
                (module "Capacitor_SMD:C_0603" (layer "F.Cu") (tstamp "5ABCD123") (at 20 30)
                    (fp_text reference "C1" (at 0 -1))
                    (fp_text value "100n" (at 0 1))
                    (pad "1" smd rect (at -0.8 0) (size 0.8 0.9) (layers "F.Cu") (net 2 "GND"))))"#,
        )
        .unwrap();

        let map = collect_board_footprints(&board);
        assert_eq!(map.len(), 2);
        let r_mod = sexpr::parse(&map["R_0402"]).unwrap();
        assert_eq!(r_mod.key(), "footprint");
        assert_eq!(r_mod.arg(0), "R_0402");
        assert!(r_mod.get("at").is_none(), "top-level at should be stripped");
        assert!(r_mod.get("uuid").is_none(), "top-level uuid should be stripped");
        assert!(r_mod.get("path").is_none());
        assert!(r_mod.get("locked").is_none());
        assert_eq!(
            r_mod
                .all("property")
                .find(|p| p.arg(0) == "Reference")
                .unwrap()
                .arg(1),
            "REF**"
        );
        // Internal child UUIDs stay intact so group/constraint references remain valid.
        assert_eq!(
            r_mod.get("fp_line").unwrap().get("uuid").unwrap().arg(0),
            "line-a"
        );
        assert!(r_mod.get("pad").unwrap().get("net").is_none());

        // Zone xy AND arc start/mid/end are all translated by (-10, -20).
        let zone = r_mod.get("zone").unwrap();
        assert!(zone.get("net").is_none() && zone.get("net_name").is_none());
        assert!(zone.get("filled_polygon").is_none());
        let pts = zone.get("polygon").unwrap().get("pts").unwrap();
        assert_eq!(pts.xy("xy"), Some([0.0, 0.0]));
        let arc = pts.get("arc").unwrap();
        assert_eq!(arc.xy("start"), Some([1.0, 0.0]));
        assert_eq!(arc.xy("mid"), Some([2.0, 1.0]));
        assert_eq!(arc.xy("end"), Some([1.0, 2.0]));

        let c_mod = sexpr::parse(&map["C_0603"]).unwrap();
        assert_eq!(
            c_mod
                .all("fp_text")
                .find(|t| t.arg(0) == "reference")
                .unwrap()
                .arg(1),
            "REF**"
        );
        assert!(c_mod.get("pad").unwrap().get("net").is_none());
    }

    #[test]
    fn front_zero_and_back_90_asymmetric_footprint_export_identical_front_geometry() {
        let front = sexpr::parse(
            r#"(footprint "Demo:Asym" (layer "F.Cu") (at 10 20)
                (property "Reference" "U1" (at 0 -2) (layer "F.SilkS") (effects (font (size 1 1))))
                (fp_line (start 0 0) (end 3 1) (layer "F.SilkS"))
                (pad "1" smd rect (at 2 1) (size 1 0.5) (layers "F.Cu" "F.Mask") (net 1 "SIG")))"#,
        )
        .unwrap();
        let back_90 = sexpr::parse(
            r#"(footprint "Demo:Asym" (layer "B.Cu") (at 50 60 90)
                (property "Reference" "U2" (at 0 2 90) (layer "B.SilkS") (effects (font (size 1 1)) (justify mirror)))
                (fp_line (start 0 0) (end 3 -1) (layer "B.SilkS"))
                (pad "1" smd rect (at 2 -1 90) (size 1 0.5) (layers "B.Cu" "B.Mask") (net 2 "OTHER")))"#,
        )
        .unwrap();

        let (n1, mod1) = footprint_to_library_mod(&front, None).unwrap();
        let (n2, mod2) = footprint_to_library_mod(&back_90, None).unwrap();
        assert_eq!(n1, "Asym");
        assert_eq!(n2, "Asym");
        assert_eq!(
            mod1, mod2,
            "front 0° and back 90° must normalize to identical front 0° .kicad_mod"
        );
    }

    #[test]
    fn preserves_board_version_and_newer_footprint_version() {
        let modern_board = sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (footprint "Demo:Modern" (layer "F.Cu") (at 0 0)
                    (fp_text user "Hi" (at 0 0) (layer "F.SilkS")
                        (effects (font (size 2 2) (thickness 0.1) bold)))))"#,
        )
        .unwrap();
        let legacy_board = sexpr::parse(
            r#"(kicad_pcb (version 20241229)
                (footprint "Demo:Legacy" (layer "F.Cu") (at 0 0)
                    (fp_text user "Hi" (at 0 0) (layer "F.SilkS")
                        (effects (font (size 2 2) (thickness 0.16) bold))))
                (footprint "Demo:NewerFp" (version 20261130) (layer "F.Cu") (at 0 0)))"#,
        )
        .unwrap();

        let m = collect_board_footprints(&modern_board);
        let l = collect_board_footprints(&legacy_board);
        assert_eq!(
            sexpr::parse(&m["Modern"]).unwrap().get("version").unwrap().arg(0),
            "20261031"
        );
        assert_eq!(
            sexpr::parse(&l["Legacy"]).unwrap().get("version").unwrap().arg(0),
            "20241229"
        );
        assert_eq!(
            sexpr::parse(&l["NewerFp"]).unwrap().get("version").unwrap().arg(0),
            "20261130"
        );
    }

    #[test]
    fn transform_pose_and_flipped_pad_chamfer_and_deltas_match_at_pose() {
        let with_at = sexpr::parse(
            r#"(footprint "Demo:P" (layer "B.Cu") (at 10 20 90)
                (pad "1" smd roundrect (at 2 1 90) (size 1 2) (layers "B.Cu")
                    (chamfer_ratio 0.2) (chamfer top_left) (rect_delta 0.1 0.2) (offset 0.3 0.4))
                (zone (layer "B.Cu") (polygon (pts (xy 10 20) (xy 10 22) (xy 12 22)))))"#,
        )
        .unwrap();
        let with_transform = sexpr::parse(
            r#"(footprint "Demo:P" (layer "B.Cu") (transform (translate 10 20) (rotate 90) (scale 1 1))
                (pad "1" smd roundrect (at 2 1 90) (size 1 2) (layers "B.Cu")
                    (chamfer_ratio 0.2) (chamfer top_left) (rect_delta 0.1 0.2) (offset 0.3 0.4))
                (zone (layer "B.Cu") (polygon (pts (xy 0 0) (xy -2 0) (xy -2 2)))))"#,
        )
        .unwrap();

        let (_, m1) = footprint_to_library_mod(&with_at, None).unwrap();
        let (_, m2) = footprint_to_library_mod(&with_transform, None).unwrap();
        assert_eq!(m1, m2, "(transform ...) local zone and (at ...) board zone must normalize identically");

        let front_transform = sexpr::parse(
            r#"(footprint "Demo:P" (layer "F.Cu") (transform (translate 10 20) (rotate 90) (scale 1 1))
                (zone (layer "F.Cu") (polygon (pts (xy 0 0) (xy -2 0) (xy -2 2)))))"#,
        )
        .unwrap();
        let (_, mf) = footprint_to_library_mod(&front_transform, None).unwrap();
        let pf = sexpr::parse(&mf).unwrap();
        assert_eq!(
            pf.get("zone").unwrap().get("polygon").unwrap().get("pts").unwrap().xy("xy"),
            Some([0.0, 0.0])
        );

        let parsed = sexpr::parse(&m2).unwrap();
        assert!(parsed.get("transform").is_none() && parsed.get("at").is_none());
        let pad = parsed.get("pad").unwrap();
        assert_eq!(pad.xy("at"), Some([2.0, -1.0]));
        assert_eq!(pad.get("at").unwrap().num(2), None, "pad angle should be 0 (omitted)");
        assert_eq!(pad.get("chamfer").unwrap().arg(0), "bottom_left");
        assert_eq!(pad.xy("rect_delta"), Some([0.1, -0.2]));
        assert_eq!(pad.xy("offset"), Some([0.3, -0.4]));
        assert_eq!(
            parsed.get("zone").unwrap().get("polygon").unwrap().get("pts").unwrap().xy("xy"),
            Some([0.0, 0.0])
        );
    }

    #[test]
    fn colliding_item_names_overwrite_in_board_order_last_wins() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (footprint "LibA:X" (layer "F.Cu") (at 0 0)
                    (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))
                (footprint "LibB:X" (layer "F.Cu") (at 10 0)
                    (pad "1" smd rect (at 0 0) (size 2 3) (layers "F.Cu"))))"#,
        )
        .unwrap();
        let map = collect_board_footprints(&board);
        assert_eq!(map.len(), 1);
        let x = sexpr::parse(&map["X"]).unwrap();
        let size = x.get("pad").unwrap().get("size").unwrap();
        assert_eq!((size.num(0), size.num(1)), (Some(2.0), Some(3.0)));
    }

    #[test]
    fn writes_pretty_folder_and_rejects_bad_names_and_file_collision() {
        assert_eq!(footprint_item_name("Lib:../evil"), None);
        assert_eq!(footprint_item_name("Lib:a/b"), None);
        assert_eq!(footprint_item_name("Lib:"), None);
        assert_eq!(footprint_item_name("Lib:R_0402"), Some("R_0402"));

        assert_eq!(
            normalize_pretty_dir(PathBuf::from("/tmp/MyLib")),
            PathBuf::from("/tmp/MyLib.pretty")
        );
        assert_eq!(
            normalize_pretty_dir(PathBuf::from("/tmp/MyLib.PRETTY")),
            PathBuf::from("/tmp/MyLib.PRETTY")
        );

        let dir = tempdir().unwrap();
        let dest = dir.path().join("Out.pretty");
        let mut map = BTreeMap::new();
        map.insert("R_0402".into(), "(footprint \"R_0402\")\n".into());
        assert_eq!(write_footprints_to_pretty(&dest, &map), Ok(1));
        assert!(dest.join("R_0402.kicad_mod").is_file());

        let file_collision = dir.path().join("blocked.pretty");
        fs::write(&file_collision, "not a dir").unwrap();
        assert!(write_footprints_to_pretty(&file_collision, &map).is_err());
    }
}
