//! KiCad's Symbol Editor Export View as PNG
//! (`eeschema.SymbolLibraryControl.exportSymbolView`, `symbol_editor_control.cpp:852-890`).
use crate::canvas::{Scene, XY};
use std::path::Path;

const DEFAULT_WIDTH: u32 = 1200;
const DEFAULT_HEIGHT: u32 = 800;
const MAX_SIDE: u32 = 16384;
const MAX_PIXELS: u64 = 32 * 1024 * 1024;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Build a filesystem-safe default `<symbol>.png` filename.
pub(super) fn default_png_filename(part_name: &str) -> String {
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
        "export.png".to_owned()
    } else {
        format!("{base}.png")
    }
}

/// Convert the canvas viewport size (if laid out) into valid PNG capture dimensions together
/// with the uniform scale ratio applied to preserve aspect ratio and visible world bounds.
pub(super) fn capture_view_layout(size_px: Option<XY>) -> (u32, u32, f64) {
    let Some([w, h]) = size_px else {
        return (DEFAULT_WIDTH, DEFAULT_HEIGHT, 1.0);
    };
    if !w.is_finite() || !h.is_finite() || w < 1.0 || h < 1.0 {
        return (DEFAULT_WIDTH, DEFAULT_HEIGHT, 1.0);
    }
    let ratio = 1.0_f64
        .min(MAX_SIDE as f64 / w)
        .min(MAX_SIDE as f64 / h)
        .min((MAX_PIXELS as f64 / (w * h)).sqrt());
    let mut cw = (w * ratio).floor().clamp(1.0, MAX_SIDE as f64) as u32;
    let mut ch = (h * ratio).floor().clamp(1.0, MAX_SIDE as f64) as u32;
    let mut eff_ratio = ratio;
    if u64::from(cw) * u64::from(ch) > MAX_PIXELS {
        let extra = (MAX_PIXELS as f64 / (u64::from(cw) * u64::from(ch)) as f64).sqrt();
        cw = ((cw as f64 * extra).floor() as u32).max(1);
        ch = ((ch as f64 * extra).floor() as u32).max(1);
        eff_ratio *= extra;
    }
    (cw, ch, eff_ratio)
}

/// Use the live view camera (scaled by `scale_ratio` when dimensions were clamped) if valid;
/// otherwise fit the scene bounds into `(width, height)`.
pub(super) fn capture_view_camera(
    scene: &Scene,
    camera: (XY, f64),
    width: u32,
    height: u32,
    scale_ratio: f64,
) -> (XY, f64) {
    let ([cx, cy], scale) = camera;
    let scaled = scale * scale_ratio;
    if cx.is_finite() && cy.is_finite() && scaled.is_finite() && scaled > 0.0 {
        return ([cx, cy], scaled);
    }
    let [min_x, min_y, max_x, max_y] = scene.bounds();
    if [min_x, min_y, max_x, max_y].iter().all(|v| v.is_finite()) && max_x >= min_x && max_y >= min_y {
        let bw = (max_x - min_x).max(1.0);
        let bh = (max_y - min_y).max(1.0);
        let fit = ((width as f64 * 0.85) / bw).min((height as f64 * 0.85) / bh);
        if fit.is_finite() && fit > 0.0 {
            return ([(min_x + max_x) * 0.5, (min_y + max_y) * 0.5], fit);
        }
    }
    ([0.0, 0.0], 10.0)
}

/// Render the current symbol view into validated PNG bytes.
pub(super) fn render_view_png(
    scene: &Scene,
    camera: (XY, f64),
    size_px: Option<XY>,
) -> Result<Vec<u8>, String> {
    let (width, height, scale_ratio) = capture_view_layout(size_px);
    let cam = capture_view_camera(scene, camera, width, height, scale_ratio);
    let png = crate::canvas::capture_png(scene, cam, width, height)?;
    if png.len() < PNG_SIGNATURE.len() || &png[..PNG_SIGNATURE.len()] != PNG_SIGNATURE {
        return Err("Failed rendering symbol view as PNG.".to_owned());
    }
    Ok(png)
}

/// Write `png` to `path` via a sibling temp file + `sync_all()`.
/// When `create_new_target` is true (e.g. `.png` was appended after the save dialog),
/// uses `persist_noclobber` so an existing file is never overwritten and a failed write
/// leaves no partial target behind.
pub(super) fn write_png_atomic(
    path: &Path,
    png: &[u8],
    create_new_target: bool,
) -> Result<(), String> {
    use std::io::Write as _;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Failed creating temporary file for {}: {e}", path.display()))?;
    tmp.as_file_mut()
        .write_all(png)
        .and_then(|_| tmp.as_file_mut().sync_all())
        .map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
    if create_new_target {
        tmp.persist_noclobber(path).map_err(|e| {
            if e.error.kind() == std::io::ErrorKind::AlreadyExists {
                format!(
                    "Refusing to overwrite existing file {} without confirmation.",
                    path.display()
                )
            } else {
                format!("Failed saving {}: {}", path.display(), e.error)
            }
        })?;
    } else {
        tmp.persist(path)
            .map_err(|e| format!("Failed saving {}: {}", path.display(), e.error))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::{Item, Shape};

    #[test]
    fn default_png_filename_sanitizes_separators_and_specials() {
        assert_eq!(default_png_filename("R_Small"), "R_Small.png");
        assert_eq!(default_png_filename("LM358:A/B"), "LM358_A_B.png");
        assert_eq!(default_png_filename("..."), "export.png");
        assert_eq!(default_png_filename("  "), "export.png");
    }

    #[test]
    fn capture_view_layout_preserves_aspect_and_world_crop_under_caps() {
        assert_eq!(capture_view_layout(None), (DEFAULT_WIDTH, DEFAULT_HEIGHT, 1.0));
        assert_eq!(
            capture_view_layout(Some([0.0, 500.0])),
            (DEFAULT_WIDTH, DEFAULT_HEIGHT, 1.0)
        );
        assert_eq!(
            capture_view_layout(Some([f64::NAN, 500.0])),
            (DEFAULT_WIDTH, DEFAULT_HEIGHT, 1.0)
        );

        // 8192 x 4608 exceeds 32 MP: uniform ratio preserves visible world width (819.2 mm at 10 px/mm).
        let (w1, h1, r1) = capture_view_layout(Some([8192.0, 4608.0]));
        assert!(u64::from(w1) * u64::from(h1) <= MAX_PIXELS);
        let (_, s1) = capture_view_camera(&Scene::default(), ([0.0, 0.0], 10.0), w1, h1, r1);
        let world_w1 = w1 as f64 / s1;
        assert!((world_w1 - 819.2).abs() < 0.2, "expected ~819.2 mm, got {world_w1}");

        // 20000 x 1000 exceeds MAX_SIDE: uniform ratio preserves 20:1 aspect ratio and world width.
        let (w2, h2, r2) = capture_view_layout(Some([20000.0, 1000.0]));
        assert_eq!(w2, 16384);
        assert_eq!(h2, 819);
        let (_, s2) = capture_view_camera(&Scene::default(), ([0.0, 0.0], 10.0), w2, h2, r2);
        let world_w2 = w2 as f64 / s2;
        assert!((world_w2 - 2000.0).abs() < 0.5, "expected ~2000.0 mm, got {world_w2}");
    }

    #[test]
    fn render_view_png_produces_valid_png_and_atomic_write_guards_create_new() {
        let scene = Scene::new(vec![
            Item {
                id: 1,
                layer: 0,
                color: 0xcc3333ff,
                shape: Shape::Rect([0.0, 0.0], [5.0, 3.0], 0.0, 0.25),
            },
            Item {
                id: 2,
                layer: 0,
                color: 0x2266ccff,
                shape: Shape::Line([-5.0, 0.0], [-2.5, 0.0], 0.2),
            },
        ]);
        let png = render_view_png(&scene, ([0.0, 0.0], 20.0), Some([160.0, 120.0])).unwrap();
        assert_eq!(&png[..8], PNG_SIGNATURE);

        // Fallback camera when invalid.
        let png_fallback = render_view_png(&scene, ([f64::NAN, 0.0], 0.0), None).unwrap();
        assert_eq!(&png_fallback[..8], PNG_SIGNATURE);

        // Atomic write + persist_noclobber guard.
        let dir = std::env::temp_dir().join(format!("bp-export-png-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("sym.png");
        write_png_atomic(&target, &png, true).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), png);
        // create_new_target refuses overwriting existing file.
        assert!(write_png_atomic(&target, b"bad", true).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), png);
        // Confirmed overwrite replaces atomically.
        write_png_atomic(&target, &png_fallback, false).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), png_fallback);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
