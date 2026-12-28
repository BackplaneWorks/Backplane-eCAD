//! KiCad's Schematic Export Drawing to Clipboard
//! (`eeschema.EditorControl.drawSheetOnClipboard`, `sch_editor_control.cpp:300-388,3660-3695`).
use crate::canvas::{HighContrastMode, Scene, XY};
use crate::editors::page_settings::parse_page_settings;
use std::sync::Arc;

const EXPORT_PPI: f64 = 300.0;
const MM_PER_INCH: f64 = 25.4;
const MAX_EXPORT_SIDE_PX: f64 = 4096.0;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Compute the world-space bounding box (in mm) for exporting the current schematic sheet.
/// Matches KiCad's `BOX2I(VECTOR2I(0, 0), GetPageSizeIU())` when page dimensions are available
/// (defaulting to A4 if `(paper ...)` is omitted in a valid schematic); falls back to
/// `scene_bounds` if `paper_mm` is `None`.
pub(super) fn sheet_export_bounds(
    paper_mm: Option<(f64, f64)>,
    scene_bounds: [f64; 4],
) -> Option<[f64; 4]> {
    if let Some((w, h)) = paper_mm
        && w.is_finite()
        && h.is_finite()
        && w > 0.0
        && h > 0.0
    {
        return Some([0.0, 0.0, w, h]);
    }
    let [mut min_x, mut min_y, mut max_x, mut max_y] = scene_bounds;
    if ![min_x, min_y, max_x, max_y].iter().all(|v| v.is_finite())
        || max_x < min_x
        || max_y < min_y
    {
        return None;
    }
    if max_x - min_x < 1e-6 {
        min_x -= 0.5;
        max_x += 0.5;
    }
    if max_y - min_y < 1e-6 {
        min_y -= 0.5;
        max_y += 0.5;
    }
    Some([min_x, min_y, max_x, max_y])
}

/// Compute PNG pixel dimensions at 300 PPI (proportionally capped at 4096 px on the longer side,
/// matching KiCad `sch_editor_control.cpp:305-306,359-385`) and centered fit camera `(center_mm, px_per_mm)`.
pub(super) fn sheet_export_layout(bounds: [f64; 4]) -> Option<(u32, u32, (XY, f64))> {
    let [min_x, min_y, max_x, max_y] = bounds;
    let bw = max_x - min_x;
    let bh = max_y - min_y;
    if !bw.is_finite() || !bh.is_finite() || bw <= 0.0 || bh <= 0.0 {
        return None;
    }
    let px_per_mm = EXPORT_PPI / MM_PER_INCH;
    let mut w_f = bw * px_per_mm;
    let mut h_f = bh * px_per_mm;
    let long = w_f.max(h_f);
    if long > MAX_EXPORT_SIDE_PX {
        let shrink = MAX_EXPORT_SIDE_PX / long;
        w_f *= shrink;
        h_f *= shrink;
    }
    let mut w = w_f.round().clamp(1.0, MAX_EXPORT_SIDE_PX) as u32;
    let mut h = h_f.round().clamp(1.0, MAX_EXPORT_SIDE_PX) as u32;
    if u64::from(w) * u64::from(h) > MAX_PIXELS {
        let shrink = (MAX_PIXELS as f64 / (u64::from(w) * u64::from(h)) as f64).sqrt();
        w = ((w as f64 * shrink).floor() as u32).max(1);
        h = ((h as f64 * shrink).floor() as u32).max(1);
    }
    let scale = (w as f64 / bw).min(h as f64 / bh);
    let center = [(min_x + max_x) * 0.5, (min_y + max_y) * 0.5];
    if !center[0].is_finite() || !center[1].is_finite() || !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    Some((w, h, (center, scale)))
}

/// Clone `scene` with all transient UI overlays and editor-only unseen items removed, and all
/// view layers visible (matching KiCad `sch_editor_control.cpp:300-315` printing mode).
pub(super) fn clean_scene_for_export(scene: &Scene) -> Scene {
    let mut clean = scene.clone();
    clean.hidden.clear();
    clean.selected.clear();
    clean.highlighted.clear();
    clean.lit_nets.clear();
    clean.set_probe(&[], &[]);
    clean.overlay.clear();
    clean.unseen = Arc::from([]);
    clean.guides.clear();
    clean.markers.clear();
    clean.host_markers.clear();
    clean.presence.clear();
    clean.review = None;
    clean.plan = None;
    clean.high_contrast = HighContrastMode::Normal;
    clean.keep_fills = true;
    clean.draw_bounding_boxes = false;
    clean
}

/// Extract `(width_mm, height_mm)` from schematic source text via `parse_page_settings`.
pub(super) fn paper_dimensions_from_source(src: &str) -> Option<(f64, f64)> {
    parse_page_settings(src).ok().map(|p| p.dimensions_mm())
}

/// Render the clean schematic sheet (including worksheet and embedded images) onto a transparent
/// RGBA PNG surface (`[0, 0, 0, 0]` background).
pub(super) fn render_sheet_to_clipboard_png(
    scene: &Scene,
    paper_mm: Option<(f64, f64)>,
) -> Result<Vec<u8>, String> {
    let bounds = sheet_export_bounds(paper_mm, scene.bounds())
        .ok_or_else(|| "Cannot create the schematic image.".to_owned())?;
    let (width, height, camera) = sheet_export_layout(bounds)
        .ok_or_else(|| "Cannot create the schematic image.".to_owned())?;
    let clean = clean_scene_for_export(scene);
    let png = crate::canvas::capture_png_transparent(&clean, camera, width, height)?;
    if png.len() < PNG_SIGNATURE.len() || &png[..PNG_SIGNATURE.len()] != PNG_SIGNATURE {
        return Err("Cannot create the schematic image.".to_owned());
    }
    Ok(png)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{Item, Marker, Shape};

    #[test]
    fn paper_dimensions_cover_standard_portrait_and_user() {
        let a4 = "(kicad_sch (version 20250114) (paper \"A4\"))";
        assert_eq!(paper_dimensions_from_source(a4), Some((297.0, 210.0)));

        let a4_portrait = "(kicad_sch (version 20250114) (paper \"A4\" portrait))";
        assert_eq!(paper_dimensions_from_source(a4_portrait), Some((210.0, 297.0)));

        let a3_portrait = "(kicad_sch (version 20250114) (paper \"A3\" portrait))";
        assert_eq!(paper_dimensions_from_source(a3_portrait), Some((297.0, 420.0)));

        let user = "(kicad_sch (version 20250114) (paper \"User\" 180 120))";
        assert_eq!(paper_dimensions_from_source(user), Some((180.0, 120.0)));
    }

    #[test]
    fn export_bounds_and_layout_match_kicad_300_ppi_and_4096_cap() {
        // A4 landscape (297 x 210 mm) -> 3508 x 2480 at 300 PPI.
        let b = sheet_export_bounds(Some((297.0, 210.0)), [0.0; 4]).unwrap();
        assert_eq!(b, [0.0, 0.0, 297.0, 210.0]);
        let (w, h, (center, scale)) = sheet_export_layout(b).unwrap();
        assert_eq!((w, h), (3508, 2480));
        assert!((center[0] - 148.5).abs() < 1e-6);
        assert!((center[1] - 105.0).abs() < 1e-6);
        assert!((scale - (3508.0 / 297.0)).abs() < 0.02);

        // A4 portrait (210 x 297 mm) -> 2480 x 3508.
        let bp = sheet_export_bounds(Some((210.0, 297.0)), [0.0; 4]).unwrap();
        let (wp, hp, _) = sheet_export_layout(bp).unwrap();
        assert_eq!((wp, hp), (2480, 3508));

        // A3 landscape (420 x 297 mm) -> capped at 4096 x 2896.
        let ba3 = sheet_export_bounds(Some((420.0, 297.0)), [0.0; 4]).unwrap();
        let (wa3, ha3, _) = sheet_export_layout(ba3).unwrap();
        assert_eq!((wa3, ha3), (4096, 2896));

        // Fallback to scene bounds when paper is absent.
        let fb = sheet_export_bounds(None, [10.0, 20.0, 110.0, 70.0]).unwrap();
        assert_eq!(fb, [10.0, 20.0, 110.0, 70.0]);
        let (fw, fh, _) = sheet_export_layout(fb).unwrap();
        assert_eq!((fw, fh), (1181, 591));

        // Invalid bounds without paper returns None.
        assert!(sheet_export_bounds(None, [f64::INFINITY, 0.0, 0.0, 0.0]).is_none());
    }

    #[test]
    fn render_sheet_is_transparent_rgba_and_strips_all_transient_overlays() {
        let rect = Item {
            id: 42,
            layer: 3,
            color: 0x00ff00ff,
            shape: Shape::Line([20.0, 25.0], [30.0, 25.0], 4.0),
        };
        let base_scene = Scene::new(vec![rect.clone()]);
        let clean_png = render_sheet_to_clipboard_png(&base_scene, Some((50.0, 50.0))).unwrap();
        assert!(clean_png.starts_with(PNG_SIGNATURE));
        let decoded = image::load_from_memory(&clean_png).expect("valid PNG").to_rgba8();
        assert_eq!((decoded.width(), decoded.height()), (591, 591));
        // Corner pixel outside the drawing is fully transparent.
        assert_eq!(decoded.get_pixel(0, 0).0, [0, 0, 0, 0]);
        // Center pixel inside the green stroke is light-theme mapped via `paper_ink` (`0x00ff00ff` -> `[0, 142, 0, 255]`).
        assert_eq!(decoded.get_pixel(295, 295).0, [0, 142, 0, 255]);

        // Dirty scene with hidden layer, selection, highlight, probe, tool overlay, unseen hidden
        // fields, guides, markers, and bbox debug must produce byte-identical RGBA PNG output.
        let mut dirty = base_scene.clone();
        dirty.hidden.insert(3);
        dirty.selected.insert(42);
        dirty.highlighted.insert(42);
        dirty.lit_nets.insert(7);
        dirty.set_probe(&[42], &[]);
        dirty.overlay.push(rect.clone());
        dirty.unseen = Arc::from([Item {
            id: 99,
            layer: 0,
            color: 0xff0000ff,
            shape: Shape::Rect([10.0, 10.0], [8.0, 8.0], 0.0, 0.0),
        }]);
        dirty.guides.push([[0.0, 0.0], [50.0, 50.0]]);
        dirty.markers.push(Marker {
            at: [10.0, 10.0],
            color: 0xff0000ff,
        });
        dirty.draw_bounding_boxes = true;
        let dirty_png = render_sheet_to_clipboard_png(&dirty, Some((50.0, 50.0))).unwrap();
        assert_eq!(clean_png, dirty_png);
    }

    #[test]
    fn render_sheet_maps_dark_theme_colors_for_white_contrast_and_blends_pictures() {
        fn contrast_between([r1, g1, b1, _]: [u8; 4], [r2, g2, b2, _]: [u8; 4]) -> f64 {
            let lin = |c: u8| {
                let s = f64::from(c) / 255.0;
                if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
            };
            let l1 = 0.2126 * lin(r1) + 0.7152 * lin(g1) + 0.0722 * lin(b1);
            let l2 = 0.2126 * lin(r2) + 0.7152 * lin(g2) + 0.0722 * lin(b2);
            let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
            (hi + 0.05) / (lo + 0.05)
        }

        // All six key schematic stroke/text colours reach >= 3:1 contrast on white via paper_ink.
        let samples: &[(u32, Option<[u8; 4]>)] = &[
            (0xf1f5faff, Some([32, 53, 72, 255])),  // labels
            (0xe5edf4ff, Some([32, 53, 72, 255])),  // references
            (0x6cdbdaf_f, None),                    // cyan text (values, pin names)
            (0xa3bffaff, Some([35, 88, 150, 255])), // pin numbers
            (0xff9494ff, Some([161, 41, 48, 255])), // symbol outlines
            (0x22c55eff, None),                     // wires
        ];
        for &(color, expected) in samples {
            let scene = Scene::new(vec![Item {
                id: 1,
                layer: 0,
                color,
                shape: Shape::Line([20.0, 25.0], [30.0, 25.0], 4.0),
            }]);
            let png = render_sheet_to_clipboard_png(&scene, Some((50.0, 50.0))).unwrap();
            let img = image::load_from_memory(&png).unwrap().to_rgba8();
            assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);
            let px = img.get_pixel(295, 295).0;
            if let Some(exp) = expected {
                assert_eq!(px, exp, "color {color:#010x}");
            }
            assert!(
                contrast_between(px, [255, 255, 255, 255]) >= 3.0,
                "color {color:#010x} mapped to {px:?} has low contrast {:.2}",
                contrast_between(px, [255, 255, 255, 255])
            );
        }

        // User-chosen fill colour (e.g. yellow note box `0xffff96ff`) stays intact while
        // text/stroke colour `0x94a3b8ff` over it is darkened to >= 3:1 contrast.
        let note_scene = Scene::new(vec![
            Item {
                id: 10,
                layer: 0,
                color: 0xffff96ff,
                shape: Shape::Polygon(
                    Arc::from([[15.0, 15.0], [35.0, 15.0], [35.0, 35.0], [15.0, 35.0]]),
                    0.0,
                ),
            },
            Item {
                id: 11,
                layer: 0,
                color: 0x94a3b8ff,
                shape: Shape::Line([22.0, 25.0], [28.0, 25.0], 4.0),
            },
        ]);
        let note_png = render_sheet_to_clipboard_png(&note_scene, Some((50.0, 50.0))).unwrap();
        let note_img = image::load_from_memory(&note_png).unwrap().to_rgba8();
        let fill_px = note_img.get_pixel(220, 220).0;
        let text_px = note_img.get_pixel(295, 295).0;
        assert_eq!(fill_px, [255, 255, 150, 255]);
        assert!(
            contrast_between(text_px, fill_px) >= 3.0,
            "text {text_px:?} over fill {fill_px:?} has low contrast {:.2}",
            contrast_between(text_px, fill_px)
        );

        // Dark canvas knockout / symbol background fill `0x10161eff` maps to near-white.
        let knockout_scene = Scene::new(vec![Item {
            id: 12,
            layer: 0,
            color: 0x10161eff,
            shape: Shape::Polygon(
                Arc::from([[15.0, 15.0], [35.0, 15.0], [35.0, 35.0], [15.0, 35.0]]),
                0.0,
            ),
        }]);
        let ko_png = render_sheet_to_clipboard_png(&knockout_scene, Some((50.0, 50.0))).unwrap();
        let ko_img = image::load_from_memory(&ko_png).unwrap().to_rgba8();
        assert_eq!(ko_img.get_pixel(295, 295).0, [250, 251, 251, 255]);

        // Translucent alpha < 0x80 is preserved verbatim (no paper_layer alpha/3 attenuation).
        let alpha64_scene = Scene::new(vec![
            Item {
                id: 13,
                layer: 0,
                color: 0x0000ff40,
                shape: Shape::Rect([15.0, 25.0], [8.0, 8.0], 0.0, 0.0),
            },
            Item {
                id: 14,
                layer: 0,
                color: 0x0000ff40,
                shape: Shape::Line([31.0, 25.0], [39.0, 25.0], 6.0),
            },
        ]);
        let a64_png = render_sheet_to_clipboard_png(&alpha64_scene, Some((50.0, 50.0))).unwrap();
        let a64_img = image::load_from_memory(&a64_png).unwrap().to_rgba8();
        assert_eq!(a64_img.get_pixel(177, 295).0, [0, 0, 255, 64]);
        assert_eq!(a64_img.get_pixel(413, 295).0, [0, 0, 255, 64]);

        // Junction dots (KB_LAYER_JUNCTION) match wire/bus strokes (including custom wire colours),
        // while identical filled circles on the notes layer keep their user-chosen fill colour.
        for (color, raw_rgba) in [
            (0x22c55eff_u32, [34u8, 197, 94, 255]),
            (0x44ee88ff_u32, [68u8, 238, 136, 255]),
        ] {
            let junc_scene = Scene::new(vec![
                Item {
                    id: 15,
                    layer: kicad_blood_sys::KB_LAYER_JUNCTION as i32,
                    color,
                    shape: Shape::Circle([10.0, 25.0], 4.0, 0.0),
                },
                Item {
                    id: 16,
                    layer: 0,
                    color,
                    shape: Shape::Circle([25.0, 25.0], 4.0, 0.0),
                },
                Item {
                    id: 17,
                    layer: 0,
                    color,
                    shape: Shape::Line([36.0, 25.0], [44.0, 25.0], 6.0),
                },
            ]);
            let jpng = render_sheet_to_clipboard_png(&junc_scene, Some((50.0, 50.0))).unwrap();
            let jimg = image::load_from_memory(&jpng).unwrap().to_rgba8();
            let junc_px = jimg.get_pixel(118, 295).0;
            let notes_px = jimg.get_pixel(295, 295).0;
            let wire_px = jimg.get_pixel(472, 295).0;
            assert_eq!(junc_px, wire_px, "junction dot must match mapped wire for {color:#010x}");
            assert_eq!(notes_px, raw_rgba, "notes-layer filled circle must keep raw fill for {color:#010x}");
            assert_ne!(junc_px, notes_px);
        }

        // Outline-font glyph (INK_FILL) and stroke-font line in the same colour map to the same ink,
        // while a filled rectangle on the same item ID keeps its raw colour; knockout plate darkens
        // while cut letter in 0x10161eff maps to near-white.
        let glyph_scene = Scene::new(vec![
            Item {
                id: 20,
                layer: 0,
                color: 0x94a3b8ff,
                shape: Shape::Polygon(
                    Arc::from([[5.0, 20.0], [15.0, 20.0], [15.0, 30.0], [5.0, 30.0]]),
                    crate::canvas::INK_FILL,
                ),
            },
            Item {
                id: 20,
                layer: 0,
                color: 0x94a3b8ff,
                shape: Shape::Rect([25.0, 25.0], [10.0, 10.0], 0.0, 0.0),
            },
            Item {
                id: 21,
                layer: 0,
                color: 0x94a3b8ff,
                shape: Shape::Line([36.0, 25.0], [44.0, 25.0], 6.0),
            },
            // Knockout plate (INK_FILL) + cut letter (0x10161eff).
            Item {
                id: 22,
                layer: 0,
                color: 0x94a3b8ff,
                shape: Shape::Polygon(
                    Arc::from([[5.0, 5.0], [20.0, 5.0], [20.0, 15.0], [5.0, 15.0]]),
                    crate::canvas::INK_FILL,
                ),
            },
            Item {
                id: 22,
                layer: 0,
                color: 0x10161eff,
                shape: Shape::Polygon(
                    Arc::from([[10.0, 8.0], [15.0, 8.0], [15.0, 12.0], [10.0, 12.0]]),
                    crate::canvas::INK_FILL,
                ),
            },
        ]);
        let gpng = render_sheet_to_clipboard_png(&glyph_scene, Some((50.0, 50.0))).unwrap();
        let gimg = image::load_from_memory(&gpng).unwrap().to_rgba8();
        let glyph_px = gimg.get_pixel(118, 295).0;
        let rect_px = gimg.get_pixel(295, 295).0;
        let stroke_px = gimg.get_pixel(472, 295).0;
        assert_eq!(glyph_px, stroke_px);
        assert_eq!(rect_px, [148, 163, 184, 255]);
        assert_ne!(glyph_px, rect_px);
        let plate_px = gimg.get_pixel(83, 118).0;
        let cut_px = gimg.get_pixel(148, 118).0;
        assert_eq!(plate_px, stroke_px);
        assert_eq!(cut_px, [250, 251, 251, 255]);

        // Straight-alpha Porter-Duff check: half-transparent red embedded picture
        // stays unmapped ([255, 0, 0, 128]), and 50% blue polygon over it gives [85, 0, 170, 192] ± 1.
        let mut raw_png = Vec::new();
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            16,
            16,
            image::Rgba([255, 0, 0, 128]),
        ))
        .write_to(&mut std::io::Cursor::new(&mut raw_png), image::ImageFormat::Png)
        .unwrap();
        let mut decoded = crate::canvas::pictures::decode(&raw_png, 64).unwrap();
        decoded.mm = [20.0, 20.0];
        let pic = crate::canvas::pictures::Picture {
            layer: 0,
            center: [25.0, 25.0],
            print: Arc::new(crate::canvas::pictures::Print::new(decoded, 1.0, 0.0, 1.0)),
        };
        let mut scene = Scene::new(vec![Item {
            id: 2,
            layer: 0,
            color: 0x0000ff80,
            shape: Shape::Rect([30.0, 25.0], [10.0, 20.0], 0.0, 0.0),
        }]);
        scene.pictures = Arc::from([pic]);
        let png = render_sheet_to_clipboard_png(&scene, Some((50.0, 50.0))).unwrap();
        let img = image::load_from_memory(&png).unwrap().to_rgba8();
        // Left side of picture (x=20 mm -> ~236 px, y=25 mm -> 295 px): picture alone, untouched by paper_layer.
        assert_eq!(img.get_pixel(236, 295).0, [255, 0, 0, 128]);
        // Overlap region (x=30 mm -> ~354 px, y=25 mm -> 295 px): 50% blue over 50% red -> [85, 0, 170, 192] ± 1.
        let blended = img.get_pixel(354, 295).0;
        for (got, exp) in blended.into_iter().zip([85u8, 0, 170, 192]) {
            assert!(
                got.abs_diff(exp) <= 1,
                "expected ~[85, 0, 170, 192], got {blended:?}"
            );
        }
    }
}
