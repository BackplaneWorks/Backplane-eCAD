//! KiCad's Symbol Editor & Footprint Editor SVG Export
//! (`eeschema.SymbolLibraryControl.exportSymbolAsSVG`, `symbol_editor_control.cpp:952-983`;
//! `pcbnew.ModuleEditor.exportFootprintAsSVG`, `footprint_editor_control.cpp:699-731`).
use crate::canvas::{Item, PAD_NUMBER_LAYER, Shape};
use std::fmt::Write as _;
use std::path::Path;

const SYMBOL_MARGIN_MM: f64 = 2.0;
const FOOTPRINT_MARGIN_MM: f64 = 0.5;
const FALLBACK_STROKE_MM: f64 = 0.05;

fn stroke_width(w: f64) -> f64 {
    if w > 0.0 && w.is_finite() {
        w
    } else {
        FALLBACK_STROKE_MM
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && !matches!(c, '\n' | '\r' | '\t') => {}
            c => out.push(c),
        }
    }
    out
}

fn fmt_num(v: f64) -> String {
    if !v.is_finite() || v.abs() < 5e-5 {
        return "0".to_owned();
    }
    let s = format!("{v:.4}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" || trimmed.is_empty() {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn rgba_hex_and_opacity(color: u32) -> (String, f64) {
    let r = (color >> 24) & 0xff;
    let g = (color >> 16) & 0xff;
    let b = (color >> 8) & 0xff;
    let a = (color & 0xff) as f64 / 255.0;
    (format!("#{r:02x}{g:02x}{b:02x}"), a)
}

fn opacity_attr(attr: &str, alpha: f64) -> String {
    if (alpha - 1.0).abs() < 1e-3 {
        String::new()
    } else {
        format!(" {attr}=\"{}\"", fmt_num(alpha.clamp(0.0, 1.0)))
    }
}

/// Strip editor-only decorations before SVG bounds and rendering:
/// - Footprint pad-number overlays on `canvas::PAD_NUMBER_LAYER` (`footprint_editor.rs:131-142`).
/// Symbol pin endpoint connection circles are suppressed at draw time via
/// `symbol_editor::draw_for_export` so both direct and derived (`extends`) symbols omit them
/// while genuine coincident body circles survive.
pub(super) fn filter_export_items(items: &[Item]) -> Vec<&Item> {
    items
        .iter()
        .filter(|item| item.layer != PAD_NUMBER_LAYER)
        .collect()
}

fn item_export_bounds(item: &Item) -> [f64; 4] {
    if let Shape::Arc([cx, cy], r, start_deg, sweep_deg, w) = item.shape {
        if r <= 0.0 || !r.is_finite() {
            return [cx, cy, cx, cy];
        }
        let half = stroke_width(w) * 0.5;
        if sweep_deg.abs() >= 360.0 - 1e-4 {
            return [cx - r - half, cy - r - half, cx + r + half, cy + r + half];
        }
        let pt = |deg: f64| {
            let rad = deg.to_radians();
            [cx + r * rad.cos(), cy - r * rad.sin()]
        };
        let p0 = pt(start_deg);
        let p1 = pt(start_deg + sweep_deg);
        let mut min_x = p0[0].min(p1[0]);
        let mut max_x = p0[0].max(p1[0]);
        let mut min_y = p0[1].min(p1[1]);
        let mut max_y = p0[1].max(p1[1]);
        let abs_sweep = sweep_deg.abs();
        for cardinal in [0.0, 90.0, 180.0, 270.0] {
            let offset = if sweep_deg >= 0.0 {
                (cardinal - start_deg).rem_euclid(360.0)
            } else {
                (start_deg - cardinal).rem_euclid(360.0)
            };
            if offset <= abs_sweep + 1e-9 {
                let p = pt(cardinal);
                min_x = min_x.min(p[0]);
                max_x = max_x.max(p[0]);
                min_y = min_y.min(p[1]);
                max_y = max_y.max(p[1]);
            }
        }
        return [min_x - half, min_y - half, max_x + half, max_y + half];
    }
    item.bounds()
}

fn items_bounds(items: &[&Item], margin: f64) -> [f64; 4] {
    let mut bounds: Option<[f64; 4]> = None;
    for item in items {
        let b = item_export_bounds(item);
        if !b.iter().all(|v| v.is_finite()) {
            continue;
        }
        bounds = Some(match bounds {
            Some([x, y, r, bt]) => [x.min(b[0]), y.min(b[1]), r.max(b[2]), bt.max(b[3])],
            None => b,
        });
    }
    match bounds {
        Some([x, y, r, b]) => [x - margin, y - margin, r + margin, b + margin],
        None => [-5.0, -5.0, 5.0, 5.0],
    }
}

/// Sanitize a symbol or footprint name into a default `<name>.svg` filename.
pub(super) fn default_svg_filename(part_name: &str) -> String {
    let sanitized: String = part_name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let base = sanitized.trim().trim_matches('.');
    if base.is_empty() {
        "export.svg".to_owned()
    } else {
        format!("{base}.svg")
    }
}

/// Render library canvas `items` to a self-contained SVG 1.1 document in millimetres.
/// Preserves the part's `(0, 0)` origin in the `viewBox` coordinate system and sizes the
/// `width`/`height`/`viewBox` to the bounding box of exported items (matching KiCad's
/// `SVGPlotSymbol` and `PlotFootprintToSVG`), excluding editor-only decorations.
pub(super) fn render_items_to_svg(title: &str, is_symbol: bool, items: &[Item]) -> String {
    let exported = filter_export_items(items);
    let margin = if is_symbol {
        SYMBOL_MARGIN_MM
    } else {
        FOOTPRINT_MARGIN_MM
    };
    let [min_x, min_y, max_x, max_y] = items_bounds(&exported, margin);
    let width = (max_x - min_x).max(1.0);
    let height = (max_y - min_y).max(1.0);

    let mut out = String::with_capacity(512 + exported.len() * 96);
    out.push_str("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" version=\"1.1\" width=\"{}mm\" height=\"{}mm\" viewBox=\"{} {} {} {}\">",
        fmt_num(width),
        fmt_num(height),
        fmt_num(min_x),
        fmt_num(min_y),
        fmt_num(width),
        fmt_num(height),
    );
    if !title.is_empty() {
        let _ = writeln!(out, "<title>{}</title>", xml_escape(title));
    }

    for item in exported {
        let (hex, alpha) = rgba_hex_and_opacity(item.color);
        if alpha <= 0.0 {
            continue;
        }
        let stroke_op = opacity_attr("stroke-opacity", alpha);
        let fill_op = opacity_attr("fill-opacity", alpha);

        match &item.shape {
            Shape::Line([x1, y1], [x2, y2], w) => {
                let sw = stroke_width(*w);
                let _ = writeln!(
                    out,
                    "<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\" stroke=\"{hex}\"{stroke_op} stroke-width=\"{}\" stroke-linecap=\"round\"/>",
                    fmt_num(*x1),
                    fmt_num(*y1),
                    fmt_num(*x2),
                    fmt_num(*y2),
                    fmt_num(sw),
                );
            }
            Shape::Circle([cx, cy], r, w) => {
                if *r <= 0.0 || !r.is_finite() {
                    continue;
                }
                if *w <= 0.0 {
                    let _ = writeln!(
                        out,
                        "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"{hex}\"{fill_op} stroke=\"none\"/>",
                        fmt_num(*cx),
                        fmt_num(*cy),
                        fmt_num(*r),
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"none\" stroke=\"{hex}\"{stroke_op} stroke-width=\"{}\"/>",
                        fmt_num(*cx),
                        fmt_num(*cy),
                        fmt_num(*r),
                        fmt_num(stroke_width(*w)),
                    );
                }
            }
            Shape::Arc([cx, cy], r, start_deg, sweep_deg, w) => {
                if *r <= 0.0 || !r.is_finite() || sweep_deg.abs() < 1e-6 {
                    continue;
                }
                let sw = stroke_width(*w);
                if sweep_deg.abs() >= 360.0 - 1e-4 {
                    let _ = writeln!(
                        out,
                        "<circle cx=\"{}\" cy=\"{}\" r=\"{}\" fill=\"none\" stroke=\"{hex}\"{stroke_op} stroke-width=\"{}\"/>",
                        fmt_num(*cx),
                        fmt_num(*cy),
                        fmt_num(*r),
                        fmt_num(sw),
                    );
                } else {
                    // Canvas arc angles are CCW degrees with +Y down (`y = cy - r * sin(a)`).
                    let a0 = start_deg.to_radians();
                    let a1 = (start_deg + sweep_deg).to_radians();
                    let sx = cx + r * a0.cos();
                    let sy = cy - r * a0.sin();
                    let ex = cx + r * a1.cos();
                    let ey = cy - r * a1.sin();
                    let large_arc = if sweep_deg.abs() > 180.0 { 1 } else { 0 };
                    let sweep_flag = if *sweep_deg > 0.0 { 0 } else { 1 };
                    let _ = writeln!(
                        out,
                        "<path d=\"M {} {} A {} {} 0 {large_arc} {sweep_flag} {} {}\" fill=\"none\" stroke=\"{hex}\"{stroke_op} stroke-width=\"{}\" stroke-linecap=\"round\"/>",
                        fmt_num(sx),
                        fmt_num(sy),
                        fmt_num(*r),
                        fmt_num(*r),
                        fmt_num(ex),
                        fmt_num(ey),
                        fmt_num(sw),
                    );
                }
            }
            Shape::Rect([cx, cy], [rw, rh], angle, corner_r) => {
                if *rw <= 0.0 || *rh <= 0.0 {
                    continue;
                }
                let x = cx - rw * 0.5;
                let y = cy - rh * 0.5;
                let rx = corner_r.clamp(0.0, rw.min(*rh) * 0.5);
                let mut extra = String::new();
                if rx > 1e-5 {
                    let _ = write!(extra, " rx=\"{}\" ry=\"{}\"", fmt_num(rx), fmt_num(rx));
                }
                if angle.abs() > 1e-5 {
                    let _ = write!(
                        extra,
                        " transform=\"rotate({} {} {})\"",
                        fmt_num(-*angle),
                        fmt_num(*cx),
                        fmt_num(*cy),
                    );
                }
                let _ = writeln!(
                    out,
                    "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{extra} fill=\"{hex}\"{fill_op} stroke=\"none\"/>",
                    fmt_num(x),
                    fmt_num(y),
                    fmt_num(*rw),
                    fmt_num(*rh),
                );
            }
            Shape::Polygon(pts, w) => {
                if pts.len() < 2 || (*w <= 0.0 && pts.len() < 3) {
                    continue;
                }
                let mut coords = String::new();
                for (i, [px, py]) in pts.iter().enumerate() {
                    if i > 0 {
                        coords.push(' ');
                    }
                    let _ = write!(coords, "{},{}", fmt_num(*px), fmt_num(*py));
                }
                if *w <= 0.0 {
                    let _ = writeln!(
                        out,
                        "<polygon points=\"{coords}\" fill=\"{hex}\"{fill_op} stroke=\"none\"/>",
                    );
                } else {
                    let _ = writeln!(
                        out,
                        "<polygon points=\"{coords}\" fill=\"none\" stroke=\"{hex}\"{stroke_op} stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
                        fmt_num(stroke_width(*w)),
                    );
                }
            }
            Shape::Strokes(lines, w, ..) => {
                let mut d = String::new();
                for poly in lines.iter() {
                    if poly.is_empty() {
                        continue;
                    }
                    if !d.is_empty() {
                        d.push(' ');
                    }
                    let _ = write!(d, "M {} {}", fmt_num(poly[0][0]), fmt_num(poly[0][1]));
                    if poly.len() == 1 {
                        let _ = write!(d, " L {} {}", fmt_num(poly[0][0]), fmt_num(poly[0][1]));
                    } else {
                        for pt in &poly[1..] {
                            let _ = write!(d, " L {} {}", fmt_num(pt[0]), fmt_num(pt[1]));
                        }
                    }
                }
                if d.is_empty() {
                    continue;
                }
                let _ = writeln!(
                    out,
                    "<path d=\"{d}\" fill=\"none\" stroke=\"{hex}\"{stroke_op} stroke-width=\"{}\" stroke-linecap=\"round\" stroke-linejoin=\"round\"/>",
                    fmt_num(stroke_width(*w)),
                );
            }
            Shape::Text([x, y], text, h, angle) => {
                if text.is_empty() || *h <= 0.0 {
                    continue;
                }
                let transform = if angle.abs() > 1e-5 {
                    format!(
                        " transform=\"rotate({} {} {})\"",
                        fmt_num(-*angle),
                        fmt_num(*x),
                        fmt_num(*y),
                    )
                } else {
                    String::new()
                };
                let lines: Vec<&str> = text.lines().collect();
                if lines.len() <= 1 {
                    let _ = writeln!(
                        out,
                        "<text x=\"{}\" y=\"{}\" font-family=\"monospace\" font-size=\"{}\" text-anchor=\"middle\" dominant-baseline=\"central\"{transform} fill=\"{hex}\"{fill_op}>{}</text>",
                        fmt_num(*x),
                        fmt_num(*y),
                        fmt_num(*h),
                        xml_escape(text),
                    );
                } else {
                    let line_h = *h * 1.2;
                    let start_y = *y - (lines.len() - 1) as f64 * line_h * 0.5;
                    let _ = write!(
                        out,
                        "<text x=\"{}\" y=\"{}\" font-family=\"monospace\" font-size=\"{}\" text-anchor=\"middle\" dominant-baseline=\"central\"{transform} fill=\"{hex}\"{fill_op}>",
                        fmt_num(*x),
                        fmt_num(start_y),
                        fmt_num(*h),
                    );
                    for (i, ln) in lines.iter().enumerate() {
                        let ly = start_y + i as f64 * line_h;
                        let _ = write!(
                            out,
                            "<tspan x=\"{}\" y=\"{}\">{}</tspan>",
                            fmt_num(*x),
                            fmt_num(ly),
                            xml_escape(ln),
                        );
                    }
                    out.push_str("</text>\n");
                }
            }
        }
    }

    out.push_str("</svg>\n");
    out
}

/// Write `svg` to `path` atomically (sibling temp file + rename).
pub(super) fn write_svg_atomic(path: &Path, svg: &str) -> Result<(), String> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("export.svg");
    let pid = std::process::id();
    let mut tmp = None;
    for attempt in 0..32u32 {
        let candidate = parent.join(format!(".{stem}.tmp-{pid}-{attempt}"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut file) => {
                use std::io::Write as _;
                if let Err(e) = file.write_all(svg.as_bytes()).and_then(|_| file.sync_all()) {
                    let _ = std::fs::remove_file(&candidate);
                    return Err(format!("Failed writing {}: {e}", path.display()));
                }
                tmp = Some(candidate);
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Failed creating {}: {e}", path.display())),
        }
    }
    let tmp = tmp.ok_or_else(|| format!("Failed creating temporary file for {}", path.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Failed saving {}: {e}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn renders_all_shape_variants_and_parses_cleanly_with_usvg() {
        let items = vec![
            Item {
                id: 1,
                layer: 0,
                color: 0xcc3333ff,
                shape: Shape::Line([0.0, 0.0], [5.0, 0.0], 0.25),
            },
            Item {
                id: 2,
                layer: 0,
                color: 0x33aa55cc,
                shape: Shape::Circle([2.5, 2.0], 1.0, 0.0),
            },
            Item {
                id: 3,
                layer: 0,
                color: 0x3366ccff,
                shape: Shape::Arc([0.0, 0.0], 3.0, 0.0, 270.0, 0.15),
            },
            Item {
                id: 4,
                layer: 0,
                color: 0xffaa00ff,
                shape: Shape::Rect([4.0, 1.0], [2.0, 1.0], 45.0, 0.2),
            },
            Item {
                id: 5,
                layer: 0,
                color: 0x8844aaff,
                shape: Shape::Polygon(Arc::from([[0.0, 0.0], [2.0, 0.0], [1.0, 2.0]]), 0.1),
            },
            Item {
                id: 6,
                layer: 0,
                color: 0x112233ff,
                shape: Shape::Strokes(
                    Arc::from([vec![[0.0, -1.0], [1.0, -1.0], [1.0, -2.0]]]),
                    0.15,
                    1.0,
                    "R1".into(),
                ),
            },
            Item {
                id: 7,
                layer: 0,
                color: 0x222222ff,
                shape: Shape::Text([2.0, -2.0], "A&B <1>".into(), 1.27, 90.0),
            },
        ];

        let svg = render_items_to_svg("R_Small & <Test>", false, &items);
        assert!(svg.contains("<title>R_Small &amp; &lt;Test&gt;</title>"));
        assert!(svg.contains("A&amp;B &lt;1&gt;"));
        assert!(svg.contains("fill-opacity=\"0.8\""));
        assert!(svg.contains("A 3 3 0 1 0 "));
        assert!(svg.contains("transform=\"rotate(-45 4 1)\""));

        let opts = usvg::Options::default();
        let tree = usvg::Tree::from_str(&svg, &opts).expect("exported SVG must parse cleanly");
        assert!(tree.size().width() > 0.0);
        assert!(tree.size().height() > 0.0);
    }

    #[test]
    fn default_svg_filename_sanitizes_separators_and_specials() {
        assert_eq!(default_svg_filename("R_0603:1608"), "R_0603_1608.svg");
        assert_eq!(default_svg_filename("a/b\\c"), "a_b_c.svg");
        assert_eq!(default_svg_filename("..."), "export.svg");
    }

    #[test]
    fn filters_pad_number_overlay_but_keeps_silk_text_and_positive_quadrant_origin() {
        let items = vec![
            Item {
                id: 1,
                layer: 0,
                color: 0xcc3333ff,
                shape: Shape::Rect([12.0, 12.0], [2.0, 2.0], 0.0, 0.0),
            },
            // Editor-only pad number overlay on PAD_NUMBER_LAYER: must be excluded from bounds and SVG.
            Item {
                id: 1,
                layer: PAD_NUMBER_LAYER,
                color: 0xffffffff,
                shape: Shape::Text([12.0, 12.0], "42".into(), 1.0, 0.0),
            },
            // Real silk text "42" in positive quadrant: must be preserved with original coordinates.
            Item {
                id: 2,
                layer: 37,
                color: 0x0088ccff,
                shape: Shape::Text([16.0, 12.0], "42".into(), 1.0, 0.0),
            },
        ];
        let svg = render_items_to_svg("FP42", false, &items);
        assert_eq!(svg.matches(">42<").count(), 1);
        assert!(svg.contains("x=\"16\" y=\"12\""));
        // Origin (0,0) is outside the positive-quadrant viewBox; viewBox starts > 0.
        assert!(svg.contains("viewBox=\"10.5 "));
    }

    #[test]
    fn derived_symbol_export_omits_pin_markers_and_keeps_coincident_body_circle_and_inversion_bubble() {
        use crate::editors::{
            library::{LibDoc, Unit},
            symbol_editor,
        };
        let dir = std::env::temp_dir().join(format!(
            "kb_svg_derived_{}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("test.kicad_sym");
        let lib_src = r#"(kicad_symbol_lib (version 20241209)
            (symbol "Base"
                (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (property "Value" "Base" (at 0 0 0) (effects (font (size 1.27 1.27))))
                (symbol "Base_1_1"
                    (circle (center 1 2) (radius 0.25) (stroke (width 0.05)))
                    (pin input line (at 1 2 0) (length 2.54) (name "A" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))))
                    (pin input inverted (at 1 -2 0) (length 2.54) (name "B" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))))
                )
            )
            (symbol "Derived" (extends "Base")
                (property "Reference" "U" (at 0 4 0) (effects (font (size 1.27 1.27))))
                (property "Value" "DerivedVal" (at 0 -4 0) (effects (font (size 1.27 1.27))))
            )
        )"#;
        std::fs::write(&path, lib_src).unwrap();
        let doc = LibDoc::open(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let derived_idx = doc
            .parts()
            .into_iter()
            .find(|(_, name)| name == "Derived")
            .unwrap()
            .0;
        let derived = doc.cell(derived_idx).unwrap();
        let items = symbol_editor::draw_for_export(&doc, derived, Unit { number: 1, style: 1 });
        let svg = render_items_to_svg("Derived", true, &items);

        // Genuine 0.25 mm body circle at (1, -2) (canvas Y-down) survives AND inverted pin's
        // 0.635 mm bubble survives; neither pin's 0.25 mm editor endpoint circle is drawn.
        assert_eq!(svg.matches("<circle ").count(), 2);
        assert!(svg.contains("cx=\"1\" cy=\"-2\" r=\"0.25\""));
        assert!(svg.contains("r=\"0.635\""));
        assert!(!svg.contains("cx=\"1\" cy=\"2\" r=\"0.25\""));
    }

    #[test]
    fn tight_arc_bounds_symbol_2mm_margin_and_thin_stroke_width() {
        let items = vec![Item {
            id: 1,
            layer: 0,
            color: 0x840000ff,
            shape: Shape::Arc([20.0, 20.0], 10.0, 0.0, 90.0, 0.2),
        }];
        let svg = render_items_to_svg("ArcOnly", true, &items);
        assert!(svg.contains("viewBox=\"17.9 7.9 14.2 14.2\""));
        assert!(svg.contains("width=\"14.2mm\" height=\"14.2mm\""));

        // Thin positive stroke width (0.02 mm) is preserved instead of clamped up to 0.05.
        let thin = vec![Item {
            id: 2,
            layer: 37,
            color: 0x0088ccff,
            shape: Shape::Line([0.0, 0.0], [5.0, 0.0], 0.02),
        }];
        let thin_svg = render_items_to_svg("Thin", false, &thin);
        assert!(thin_svg.contains("stroke-width=\"0.02\""));
    }
}
