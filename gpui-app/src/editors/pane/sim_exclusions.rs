//! Visual markers for schematic items excluded from simulation
//! (`eeschema.EditorControl.markSimExclusions`, `sch_editor_control.cpp:3825`,
//! `sch_painter.cpp:2973-3005, 3559-3590`).

use std::collections::HashMap;

use crate::canvas::{Item, Rect, Scene, Shape, XY};
use crate::editors::sexpr::Sexpr;

/// KiCad `ADVANCED_CFG::m_ExcludeFromSimulationLineWidth = 25` mils (`advanced_config.cpp:343`).
pub(super) const EXCLUDE_SIM_STROKE_MM: f64 = 25.0 * 0.0254;
/// KiCad `DEFAULT_LINE_WIDTH_MILS = 6` mils (`sch_sheet.cpp:1271`), used when sheet border width is 0.
pub(super) const DEFAULT_SCH_LINE_WIDTH_MM: f64 = 6.0 * 0.0254;
/// KiCad `LAYER_EXCLUDED_FROM_SIM` (`builtin_color_themes.h:41`: `rgba(194, 194, 194, 0.95)`).
pub(super) const SYMBOL_MARKER_COLOR: u32 = 0xc2c2c2f2;
/// Sheet exclusion marker uses 0.5 alpha (`sch_painter.cpp:3569`).
pub(super) const SHEET_MARKER_COLOR: u32 = 0xc2c2c280;
/// Circle fill uses 0.1 alpha (`sch_painter.cpp:2999, 3585`).
pub(super) const CIRCLE_FILL_COLOR: u32 = 0xc2c2c21a;

const CURVE_STEPS: usize = 12;

fn union_rect(a: Rect, b: Rect) -> Rect {
    [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]
}

fn eval_cubic(p0: XY, p1: XY, p2: XY, p3: XY, t: f64) -> XY {
    let u = 1.0 - t;
    let uu = u * u;
    let tt = t * t;
    let uuu = uu * u;
    let ttt = tt * t;
    [
        uuu * p0[0] + 3.0 * uu * t * p1[0] + 3.0 * u * tt * p2[0] + ttt * p3[0],
        uuu * p0[1] + 3.0 * uu * t * p1[1] + 3.0 * u * tt * p2[1] + ttt * p3[1],
    ]
}

/// Build the KiCad `LAYER_EXCLUDED_FROM_SIM` overlay geometry for one excluded symbol or sheet
/// (`sch_painter.cpp:2976-3005`, `3562-3590`).
pub(super) fn build_marker_items(bbox: Rect, is_sheet: bool) -> Vec<Item> {
    let stroke = EXCLUDE_SIM_STROKE_MM;
    let half = 0.5 * stroke;
    let x0 = bbox[0] - half;
    let y0 = bbox[1] - half;
    let x1 = bbox[2] + half;
    let y1 = bbox[3] + half;
    let color = if is_sheet {
        SHEET_MARKER_COLOR
    } else {
        SYMBOL_MARKER_COLOR
    };

    let mut items = Vec::with_capacity(3 + CURVE_STEPS);
    // Inflated bounding box outline.
    items.push(Item {
        id: 0,
        layer: 0,
        color,
        shape: Shape::Polygon([[x0, y0], [x1, y0], [x1, y1], [x0, y1]].into(), stroke),
    });

    // Bottom-right simulation badge: circle + sine-wave cubic Bezier curve.
    let offset = 2.0 * stroke;
    let center = [x1 + offset + stroke, y1 - offset];
    items.push(Item {
        id: 0,
        layer: 0,
        color: CIRCLE_FILL_COLOR,
        shape: Shape::Circle(center, offset, 0.0),
    });
    items.push(Item {
        id: 0,
        layer: 0,
        color,
        shape: Shape::Circle(center, offset, stroke),
    });

    let left = [center[0] - offset, center[1]];
    let right = [center[0] + offset, center[1]];
    let top = [center[0], center[1] + offset];
    let bottom = [center[0], center[1] - offset];
    let mut prev = left;
    for step in 1..=CURVE_STEPS {
        let t = step as f64 / CURVE_STEPS as f64;
        let next = eval_cubic(left, top, bottom, right, t);
        items.push(Item {
            id: 0,
            layer: 0,
            color,
            shape: Shape::Line(prev, next, stroke),
        });
        prev = next;
    }
    items
}

/// Collect body-graphic bounding boxes for all symbols in `scene` in one O(N) pass
/// (`KB_LAYER_SYMBOL` primitives owned directly by each symbol ID, excluding pins/fields/notes).
pub(super) fn symbol_body_bounds(scene: &Scene, sym_layer: i32) -> HashMap<u64, Rect> {
    let mut body: HashMap<u64, Rect> = HashMap::new();
    for (item, &b) in scene.items().iter().zip(scene.boxes()) {
        if item.id != 0 && item.layer == sym_layer {
            body.entry(item.id)
                .and_modify(|r| *r = union_rect(*r, b))
                .or_insert(b);
        }
    }
    body
}

fn sub_symbol_unit_style(name: &str) -> (u32, u32) {
    let parts: Vec<&str> = name.rsplitn(3, '_').collect();
    if parts.len() == 3
        && let (Ok(style), Ok(unit)) = (parts[0].parse::<u32>(), parts[1].parse::<u32>())
    {
        return (unit, style);
    }
    (0, 0)
}

fn pin_is_hidden(pin: &Sexpr) -> bool {
    pin.items().iter().skip(1).any(|c| match c {
        Sexpr::Atom(tok) => tok == "hide",
        Sexpr::List(_) => c.key() == "hide" && c.arg(0) != "no",
    })
}

/// Compute the bounding box of all visible pin roots (body-attached ends) for a placed
/// `(symbol ...)` in schematic `+Y` down space (`lib_symbol.cpp:1814-1837`, `sch_pin.cpp:1127-1133`).
pub(super) fn visible_pin_roots_bounds(
    sch_root: &Sexpr,
    sym: &Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
    active_variant: Option<&str>,
) -> Option<Rect> {
    let lib_symbols = sch_root.get("lib_symbols")?;
    let at = sym.get("at")?;
    let sx = at.num(0)?;
    let sy = at.num(1)?;
    let sdeg = at.num(2).unwrap_or(0.0);
    let mirror = sym.get("mirror").map(|m| m.arg(0)).unwrap_or_default();
    let mirror_x = mirror == "x";
    let mirror_y = mirror == "y";
    let sym_style = sym
        .get("body_style")
        .or_else(|| sym.get("convert"))
        .and_then(|c| c.arg(0).parse::<u32>().ok())
        .unwrap_or(1);

    // Resolve instance unit + optional variant alternate symbol override for the active sheet path.
    let mut sym_unit = sym
        .get("unit")
        .and_then(|u| u.arg(0).parse::<u32>().ok())
        .unwrap_or(1);
    let mut variant_lib_id: Option<String> = None;
    if let Some(path_node) = find_sym_instance_path(sym, project, sheet_path) {
        if let Some(u) = path_node
            .get("unit")
            .and_then(|u| u.arg(0).parse::<u32>().ok())
        {
            sym_unit = u;
        }
        if let Some(vname) = active_variant.filter(|s| !s.is_empty())
            && let Some(v) = path_node.all("variant").find(|v| {
                v.get("name")
                    .map(|n| n.arg(0))
                    .unwrap_or_else(|| v.arg(0))
                    == vname
            })
            && let Some(alt) = v.get("symbol").map(|s| s.arg(0)).filter(|s| !s.is_empty())
        {
            variant_lib_id = Some(alt);
        }
    }

    let base_lib_id = sym.get("lib_id").map(|n| n.arg(0)).unwrap_or_default();
    let owned_key: String = if let Some(alt) = variant_lib_id {
        alt
    } else if let Some(ln) = sym
        .get("lib_name")
        .map(|n| n.arg(0))
        .filter(|s| !s.is_empty())
    {
        ln
    } else {
        base_lib_id.clone()
    };
    let default_ns = base_lib_id.split_once(':').map(|(ns, _)| ns);
    let flat = super::library_diff::flatten_symbol_in_container(lib_symbols, &owned_key, default_ns)
        .or_else(|| {
            if owned_key != base_lib_id {
                super::library_diff::flatten_symbol_in_container(lib_symbols, &base_lib_id, default_ns)
            } else {
                None
            }
        })?;

    let mut bounds: Option<Rect> = None;
    for sub in flat.all("symbol") {
        let (u, s) = sub_symbol_unit_style(&sub.arg(0));
        if (u != 0 && u != sym_unit) || (s != 0 && s != sym_style) {
            continue;
        }
        for pin in sub.all("pin") {
            if pin_is_hidden(pin) {
                continue;
            }
            let Some(pat) = pin.get("at") else { continue };
            let (Some(px), Some(py)) = (pat.num(0), pat.num(1)) else {
                continue;
            };
            let pdeg = pat.num(2).unwrap_or(0.0);
            let len = pin.get("length").and_then(|l| l.num(0)).unwrap_or(0.0);
            let (sin_p, cos_p) = pdeg.to_radians().sin_cos();
            let root_local = [px + len * cos_p, py + len * sin_p];
            let root_sch = crate::editors::schematic_review::transform_pin(
                [sx, sy],
                sdeg,
                mirror_x,
                mirror_y,
                root_local,
            );
            let pt_rect = [root_sch[0], root_sch[1], root_sch[0], root_sch[1]];
            bounds = Some(match bounds {
                Some(b) => union_rect(b, pt_rect),
                None => pt_rect,
            });
        }
    }
    bounds
}

fn find_sym_instance_path<'a>(
    sym: &'a Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
) -> Option<&'a Sexpr> {
    let want_path = sheet_path?.trim_end_matches('/');
    let want_path = if want_path.is_empty() { "/" } else { want_path };
    let inst = sym.get("instances")?;
    let mut fallback = None;
    for proj in inst.all("project") {
        let pname = proj.arg(0);
        let proj_matches = project.is_none_or(|p| p == pname);
        for path in proj.all("path") {
            let p = path.arg(0);
            let norm = p.trim_end_matches('/');
            let norm = if norm.is_empty() { "/" } else { norm };
            if norm == want_path {
                if proj_matches {
                    return Some(path);
                }
                if fallback.is_none() {
                    fallback = Some(path);
                }
            }
        }
    }
    fallback
}

/// Fast pre-parse scan: returns `true` only if `text` contains an `exclude_from_sim`
/// token whose value is NOT `no` (handling whitespace/line breaks, bare `(exclude_from_sim)`,
/// and variant overrides). Avoids full S-expr parsing on sheets with no exclusions.
pub(super) fn may_have_sim_exclusions(text: &str) -> bool {
    let mut rest = text;
    while let Some(idx) = rest.find("exclude_from_sim") {
        let after = &rest[idx + "exclude_from_sim".len()..];
        let trimmed = after.trim_start();
        if let Some(after_no) = trimmed.strip_prefix("no") {
            let next_is_delim = after_no
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || c == ')' || c == '(');
            if !next_is_delim {
                return true;
            }
        } else {
            return true;
        }
        rest = after;
    }
    false
}

/// Extract the body bounding box `[x0, y0, x1, y1]` of a `(sheet (at x y) (size w h) ...)` node,
/// inflated by half its border stroke width (`sch_sheet.cpp:1263-1271, 1330-1347`).
/// Zero or absent border width falls back to `default_line_width_mm` (KiCad schematic default 6 mil).
pub(super) fn sheet_body_bounds(sheet: &Sexpr, default_line_width_mm: f64) -> Option<Rect> {
    let at = sheet.get("at")?;
    let size = sheet.get("size")?;
    let x = at.num(0)?;
    let y = at.num(1)?;
    let w = size.num(0)?;
    let h = size.num(1)?;
    let border = sheet
        .get("stroke")
        .and_then(|s| s.get("width"))
        .and_then(|w| w.num(0))
        .filter(|&bw| bw > 0.0)
        .unwrap_or(default_line_width_mm);
    let half = 0.5 * border;
    Some([
        x.min(x + w) - half,
        y.min(y + h) - half,
        x.max(x + w) + half,
        y.max(y + h) + half,
    ])
}

fn is_excluded_from_sim(
    item: &Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
    active_variant: Option<&str>,
) -> bool {
    if let Some(vname) = active_variant.filter(|s| !s.is_empty())
        && let Some(path_node) = find_sym_instance_path(item, project, sheet_path)
        && let Some(v) = path_node.all("variant").find(|v| {
            v.get("name")
                .map(|n| n.arg(0))
                .unwrap_or_else(|| v.arg(0))
                == vname
        })
        && let Some(entry) = v.get("exclude_from_sim")
    {
        return entry.arg(0) == "yes";
    }
    item.get("exclude_from_sim")
        .is_some_and(|n| n.arg(0) == "yes")
}

/// Collect all `LAYER_EXCLUDED_FROM_SIM` overlay markers for a schematic root S-expr.
pub(super) fn collect_sim_exclusion_markers(
    sch_root: &Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
    active_variant: Option<&str>,
    mut resolve_symbol_bounds: impl FnMut(&str) -> Option<Rect>,
) -> Vec<Item> {
    let mut out = Vec::new();
    for sym in sch_root.all("symbol") {
        if !is_excluded_from_sim(sym, project, sheet_path, active_variant) {
            continue;
        }
        let Some(uuid) = sym.get("uuid").map(|u| u.arg(0)).filter(|u| !u.is_empty()) else {
            continue;
        };
        let scene_body = resolve_symbol_bounds(&uuid);
        let pin_roots = visible_pin_roots_bounds(sch_root, sym, project, sheet_path, active_variant);
        let combined = match (scene_body, pin_roots) {
            (Some(a), Some(b)) => Some(union_rect(a, b)),
            (Some(a), None) | (None, Some(a)) => Some(a),
            (None, None) => None,
        };
        if let Some(bbox) = combined {
            out.extend(build_marker_items(bbox, false));
        }
    }
    for sheet in sch_root.all("sheet") {
        if !is_excluded_from_sim(sheet, project, sheet_path, active_variant) {
            continue;
        }
        if let Some(bbox) = sheet_body_bounds(sheet, DEFAULT_SCH_LINE_WIDTH_MM) {
            out.extend(build_marker_items(bbox, true));
        }
    }
    out
}

/// Cached overlay state for `mark_sim_exclusions` on one schematic `Sheet`.
#[derive(Default)]
pub(super) struct SimExclusionCache {
    key: Option<(u64, Option<(String, String)>, String, String)>,
    items: Vec<Item>,
}

impl SimExclusionCache {
    pub(super) fn items(&self) -> &[Item] {
        &self.items
    }

    pub(super) fn clear(&mut self) {
        self.key = None;
        self.items.clear();
    }

    pub(super) fn sync(
        &mut self,
        enabled: bool,
        revision: u64,
        shown_copy: Option<(String, String)>,
        sheet_path: &str,
        active_variant: &str,
        build: impl FnOnce() -> Vec<Item>,
    ) {
        if !enabled {
            self.clear();
            return;
        }
        let want = (
            revision,
            shown_copy,
            sheet_path.to_string(),
            active_variant.to_string(),
        );
        if self.key.as_ref() == Some(&want) {
            return;
        }
        self.items = build();
        self.key = Some(want);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::parse;

    #[test]
    fn collects_symbols_and_sheets_respecting_active_variant_and_sheet_path() {
        let sch = parse(
            r#"(kicad_sch (version 20261130)
                (symbol (lib_id "Device:R") (at 10 20 0) (exclude_from_sim yes) (uuid "sym-base")
                    (instances (project "demo" (path "/root"
                        (variant (name "SimOn") (exclude_from_sim no))
                    )))
                )
                (symbol (lib_id "Device:C") (at 30 40 0) (exclude_from_sim no) (uuid "sym-var")
                    (instances (project "demo" (path "/root"
                        (variant (name "SimOn") (exclude_from_sim yes))
                    )))
                )
                (sheet (at 50 60) (size 20 10) (exclude_from_sim yes) (uuid "sh-1"))
            )"#,
        )
        .unwrap();

        let bounds = |uuid: &str| match uuid {
            "sym-base" => Some([8.0, 16.0, 12.0, 24.0]),
            "sym-var" => Some([28.0, 36.0, 32.0, 44.0]),
            _ => None,
        };

        // Default variant: sym-base (excluded) + sh-1 (excluded) => 2 markers.
        let default_items =
            collect_sim_exclusion_markers(&sch, Some("demo"), Some("/root"), None, bounds);
        let per_marker = 3 + CURVE_STEPS;
        assert_eq!(default_items.len(), 2 * per_marker);
        assert_eq!(default_items[0].color, SYMBOL_MARKER_COLOR);
        assert_eq!(default_items[per_marker].color, SHEET_MARKER_COLOR);

        // Active variant "SimOn": sym-base is re-included, sym-var is excluded, sh-1 stays excluded.
        let var_items = collect_sim_exclusion_markers(
            &sch,
            Some("demo"),
            Some("/root"),
            Some("SimOn"),
            bounds,
        );
        assert_eq!(var_items.len(), 2 * per_marker);
        match &var_items[0].shape {
            Shape::Polygon(pts, w) => {
                assert!((w - EXCLUDE_SIM_STROKE_MM).abs() < 1e-9);
                let half = 0.5 * EXCLUDE_SIM_STROKE_MM;
                assert!((pts[0][0] - (28.0 - half)).abs() < 1e-9);
                assert!((pts[2][1] - (44.0 + half)).abs() < 1e-9);
            }
            other => panic!("expected outline polygon, got {other:?}"),
        }
    }

    #[test]
    fn symbol_body_bounds_and_pin_roots_match_kicad_get_body_bounding_box() {
        let sym_layer = 10;
        let scene = Scene::new(vec![
            Item {
                id: 1,
                layer: sym_layer,
                color: 0xffffffff,
                shape: Shape::Rect([0.0, 0.0], [2.0, 2.0], 0.0, 0.2),
            },
            // Non-symbol layer (e.g. DNP cross on notes layer) must be ignored.
            Item {
                id: 1,
                layer: 20,
                color: 0xff0000ff,
                shape: Shape::Line([0.0, 0.0], [100.0, 100.0], 0.5),
            },
        ]);
        let map = symbol_body_bounds(&scene, sym_layer);
        let b1 = map.get(&1).expect("sym 1 bounds");
        assert!(b1[0] >= -1.2 && b1[2] <= 1.2);

        // Pin-only symbol at origin, visible pins (at -5 0 0)(length 3) and (at 5 0 180)(length 3),
        // long pin names, plus a hidden pin at (-20, 0).
        // Body x must be -2..2 and outline -2.3175..2.3175 regardless of names or hidden pin.
        let sch = parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "L:PinOnly"
                        (symbol "PinOnly_1_1"
                            (pin passive line (at -5 0 0) (length 3) (name "VERY_LONG_PIN_NAME_LEFT") (number "1"))
                            (pin passive line (at 5 0 180) (length 3) (name "VERY_LONG_PIN_NAME_RIGHT") (number "2"))
                            (pin passive line (at -20 0 0) (length 2) (hide yes) (name "HIDDEN") (number "3"))
                        )
                    )
                )
                (symbol (lib_id "L:PinOnly") (at 0 0 0) (unit 1) (exclude_from_sim yes) (uuid "po-1"))
            )"#,
        )
        .unwrap();
        let items = collect_sim_exclusion_markers(&sch, None, None, None, |_| None);
        assert_eq!(items.len(), 3 + CURVE_STEPS);
        match &items[0].shape {
            Shape::Polygon(pts, _) => {
                assert!((pts[0][0] - (-2.3175)).abs() < 1e-9);
                assert!((pts[2][0] - 2.3175).abs() < 1e-9);
                assert!((pts[0][1] - (-0.3175)).abs() < 1e-9);
                assert!((pts[2][1] - 0.3175).abs() < 1e-9);
            }
            other => panic!("expected polygon, got {other:?}"),
        }

        // Small body graphic (-1..1) + same pins -> union extends to -2..2 (not clipped to -1..1).
        let with_body = collect_sim_exclusion_markers(&sch, None, None, None, |_| {
            Some([-1.0, -1.0, 1.0, 1.0])
        });
        match &with_body[0].shape {
            Shape::Polygon(pts, _) => {
                assert!((pts[0][0] - (-2.3175)).abs() < 1e-9);
                assert!((pts[2][0] - 2.3175).abs() < 1e-9);
                assert!((pts[0][1] - (-1.3175)).abs() < 1e-9);
                assert!((pts[2][1] - 1.3175).abs() < 1e-9);
            }
            other => panic!("expected polygon, got {other:?}"),
        }
    }

    #[test]
    fn sheet_marker_geometry_matches_kicad_body_bbox_and_stroke_inflation() {
        // Sheet at (10,20), size (4,6), stroke 0.4 mm:
        // body bbox inflates by 0.2 -> (9.8, 19.8)..(14.2, 26.2)
        // marker inflates by 0.3175 -> (9.4825, 19.4825)..(14.5175, 26.5175)
        // circle center -> (16.4225, 25.2475), radius 1.27 mm.
        let sheet = parse(
            r#"(sheet (at 10 20) (size 4 6) (stroke (width 0.4) (type solid)) (exclude_from_sim yes))"#,
        )
        .unwrap();
        let bbox = sheet_body_bounds(&sheet, DEFAULT_SCH_LINE_WIDTH_MM).unwrap();
        assert!((bbox[0] - 9.8).abs() < 1e-9);
        assert!((bbox[1] - 19.8).abs() < 1e-9);
        assert!((bbox[2] - 14.2).abs() < 1e-9);
        assert!((bbox[3] - 26.2).abs() < 1e-9);

        let items = build_marker_items(bbox, true);
        match &items[0].shape {
            Shape::Polygon(pts, w) => {
                assert!((w - 0.635).abs() < 1e-9);
                assert!((pts[0][0] - 9.4825).abs() < 1e-9);
                assert!((pts[0][1] - 19.4825).abs() < 1e-9);
                assert!((pts[2][0] - 14.5175).abs() < 1e-9);
                assert!((pts[2][1] - 26.5175).abs() < 1e-9);
            }
            other => panic!("expected polygon, got {other:?}"),
        }
        match &items[1].shape {
            Shape::Circle(c, r, _) => {
                assert!((c[0] - 16.4225).abs() < 1e-9);
                assert!((c[1] - 25.2475).abs() < 1e-9);
                assert!((r - 1.27).abs() < 1e-9);
            }
            other => panic!("expected circle, got {other:?}"),
        }

        // Zero border falls back to schematic default line width (6 mil = 0.1524 mm).
        let zero_stroke = parse(r#"(sheet (at 10 20) (size 4 6) (stroke (width 0)))"#).unwrap();
        let zb = sheet_body_bounds(&zero_stroke, DEFAULT_SCH_LINE_WIDTH_MM).unwrap();
        assert!((zb[0] - (10.0 - 0.0762)).abs() < 1e-9);
        assert!((zb[2] - (14.0 + 0.0762)).abs() < 1e-9);
    }

    #[test]
    fn cache_clears_when_disabled_and_tracks_shown_copy_switches() {
        let mut cache = SimExclusionCache::default();
        let mut builds = 0;
        let copy_a = Some(("demo".to_string(), "/root/a".to_string()));
        let copy_b = Some(("demo".to_string(), "/root/b".to_string()));
        cache.sync(true, 1, copy_a.clone(), "/root/a", "V", || {
            builds += 1;
            build_marker_items([0.0, 0.0, 10.0, 10.0], false)
        });
        assert_eq!(builds, 1);
        assert!(!cache.items().is_empty());

        // Same key: no rebuild.
        cache.sync(true, 1, copy_a.clone(), "/root/a", "V", || {
            builds += 1;
            vec![]
        });
        assert_eq!(builds, 1);

        // Switching shared child copy A -> B without doc edit rebuilds immediately.
        cache.sync(true, 1, copy_b, "/root/b", "V", || {
            builds += 1;
            vec![]
        });
        assert_eq!(builds, 2);
        assert!(cache.items().is_empty());

        // Switching back B -> A rebuilds immediately.
        cache.sync(true, 1, copy_a.clone(), "/root/a", "V", || {
            builds += 1;
            build_marker_items([0.0, 0.0, 10.0, 10.0], false)
        });
        assert_eq!(builds, 3);
        assert!(!cache.items().is_empty());

        // Disabled: clears immediately.
        cache.sync(false, 1, copy_a, "/root/a", "V", || {
            builds += 1;
            vec![]
        });
        assert_eq!(builds, 3);
        assert!(cache.items().is_empty());
    }

    #[test]
    fn visible_pin_roots_respects_body_style_and_convert_and_fast_scan() {
        // Two-style symbol: X_1_1 pin at (-5,0,0) length 3 (root -2), X_1_2 pin at (-9,0,0) length 3 (root -6).
        let sch_body_style = parse(
            r#"(kicad_sch (version 20261130)
                (lib_symbols
                    (symbol "L:Dual"
                        (symbol "Dual_1_1"
                            (pin passive line (at -5 0 0) (length 3) (name "A") (number "1"))
                        )
                        (symbol "Dual_1_2"
                            (pin passive line (at -9 0 0) (length 3) (name "A") (number "1"))
                        )
                    )
                )
                (symbol (lib_id "L:Dual") (at 0 0 0) (unit 1) (body_style 2) (exclude_from_sim yes) (uuid "d1"))
            )"#,
        )
        .unwrap();
        let sym = sch_body_style.all("symbol").next().unwrap();
        let b = visible_pin_roots_bounds(&sch_body_style, sym, None, None, None).unwrap();
        assert!((b[0] - (-6.0)).abs() < 1e-9);
        assert!((b[2] - (-6.0)).abs() < 1e-9);

        // Fast pre-parse scan: skips `(exclude_from_sim no)` only, catches `yes` across line breaks.
        assert!(!may_have_sim_exclusions(
            r#"(kicad_sch (symbol (exclude_from_sim no)) (sheet (exclude_from_sim no)))"#
        ));
        assert!(may_have_sim_exclusions(
            "(kicad_sch (symbol (exclude_from_sim\n  yes)))"
        ));
        assert!(may_have_sim_exclusions(
            r#"(kicad_sch (symbol (exclude_from_sim no) (instances (project "p" (path "/r" (variant (name "V") (exclude_from_sim yes)))))))"#
        ));
    }
}
