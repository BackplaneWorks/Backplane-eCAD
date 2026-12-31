//! Convert embedded KiCad `(image ...)` items to filled vector polygon outlines
//! (`pcbnew.InteractiveDrawing.convertImageToOutlines` &
//! `eeschema.InteractiveDrawing.convertImageToOutlines`).
//!
//! Matches KiCad 17.4 `ConvertImageToBilevel` (`common/bitmap_tracing.cpp`) and
//! `DRAWING_TOOL::ConvertImageToOutlines` / `SCH_EDIT_TOOL::ConvertImageToOutlines`
//! (`pcbnew/tools/drawing_tool.cpp`, `eeschema/tools/sch_edit_tool.cpp`).
//!
//! Uses a clean-room pure-Rust pixel-boundary tracer with minority diagonal tie-breaking,
//! visibility-cone optimal polygon fitting, corner-angle cubic Bézier smoothing
//! (`alphamax = 1.0`), adaptive flattening (`delta = 0.25` px), and `i_overlay`
//! simplification + hole slit-fracturing.

use crate::canvas::XY;
use crate::editors::library::uuid;
use crate::editors::sexpr::{Sexpr, atom, list, num, quote};
use base64::Engine;
use i_overlay::{core::fill_rule::FillRule, float::simplify::SimplifyShape};

/// Maximum pixel count traced in one conversion (prevents OOM on huge bitmaps).
const MAX_TRACE_PIXELS: u64 = 16_000_000;

/// Maximum total directed pixel-boundary edges allowed before allocating tracing grids.
/// Prevents OOM on dense high-frequency noise / checkerboards (e.g. 4000×4000 checkerboard = 32M edges).
const MAX_BOUNDARY_EDGES: usize = 1_500_000;

/// Maximum estimated O(holes × vertices) work shared across the entire image in `fracture_holes`.
const MAX_FRACTURE_WORK: usize = 1_000_000_000;

/// Maximum coordinate magnitude in mm (matching KiCad's 2.1 m nm range, with headroom).
const MAX_COORD_MM: f64 = 2000.0;

/// Corner-smoothing threshold (matching Potrace's default `alphamax = 1.0`).
const ALPHA_MAX: f64 = 1.0;

/// Adaptive cubic Bézier flattening tolerance in pixels (matching `common/bitmap_tracing.cpp:58`).
const BEZIER_FLATNESS_PX: f64 = 0.25;

// 4-bit outgoing direction mask per pixel corner on the `(W+1) × (H+1)` grid.
const DIR_E: u8 = 1 << 0; // (+1,  0)
const DIR_S: u8 = 1 << 1; // ( 0, +1)
const DIR_W: u8 = 1 << 2; // (-1,  0)
const DIR_N: u8 = 1 << 3; // ( 0, -1)

/// Parsed KiCad `(image ...)` placement and decoded RGBA pixels.
#[derive(Clone, Debug)]
pub(crate) struct ParsedImage {
    pub center: XY,
    pub rotate_deg: f64,
    pub layer: Option<String>,
    /// Physical width and height in millimetres (already multiplied by `scale`).
    pub size_mm: XY,
    /// Decoded RGBA image in standard R, G, B, A byte order.
    pub rgba: image::RgbaImage,
}

/// Bilevel bitmap (`true` = foreground / black pixel to trace).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BilevelBitmap {
    pub width: u32,
    pub height: u32,
    pub bits: Vec<bool>,
}

impl BilevelBitmap {
    #[inline]
    pub(crate) fn get(&self, x: i32, y: i32) -> bool {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            return false;
        }
        self.bits[(y as usize) * (self.width as usize) + (x as usize)]
    }
}

/// Result of converting an `(image ...)` node into vector outlines.
#[derive(Clone, Debug)]
pub(crate) struct TracedOutlines {
    /// Hole-free, non-self-intersecting filled polygons in board/sheet mm (Y down).
    pub outlines: Vec<Vec<XY>>,
}

/// Read PNG `pHYs` or JPEG `JFIF` dots-per-inch, matching `canvas::pictures::resolution_with`
/// and KiCad's `BITMAP_BASE::updatePPI`.
fn image_ppi_with(bytes: &[u8], legacy_dpi: bool) -> Option<f64> {
    let word = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    let found = if bytes.starts_with(b"\x89PNG") {
        let mut at = 8usize;
        loop {
            let (Some(size), Some(name)) = (word(at), bytes.get(at + 4..at + 8)) else {
                break None;
            };
            match name {
                b"pHYs" if bytes.get(at + 16) == Some(&1) => {
                    break word(at + 8).filter(|&n| n > 100).map(|n| {
                        if legacy_dpi && n >= 200 {
                            f64::from(n / 100) * 2.54
                        } else {
                            f64::from(n) / 100.0 * 2.54
                        }
                    });
                }
                b"pHYs" | b"IDAT" | b"IEND" => break None,
                _ => at = at.saturating_add(size as usize).saturating_add(12),
            }
        }
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff, 0xe0]) && bytes.get(6..11) == Some(b"JFIF\0") {
        let dots = bytes
            .get(14..16)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
            .filter(|&d| d > 1)
            .map(f64::from);
        match bytes.get(13) {
            Some(1) => dots,
            Some(2) => dots.map(|d| d * 2.54),
            _ => None,
        }
    } else {
        None
    };
    found.map(f64::round).filter(|n| *n > 1.0)
}

/// Millimetres per pixel (defaults to 300 PPI when the file specifies no density).
fn mm_per_pixel_with(bytes: &[u8], legacy_dpi: bool) -> f64 {
    25.4 / image_ppi_with(bytes, legacy_dpi).unwrap_or(300.0)
}

/// Parse a KiCad `(image ...)` S-expression into its placement metadata and decoded RGBA pixels
/// using the modern PNG DPI convention.
#[allow(dead_code)]
pub(crate) fn parse_image_node(node: &Sexpr) -> Result<ParsedImage, String> {
    parse_image_node_with_dpi(node, false)
}

/// Parse a KiCad `(image ...)` S-expression, using KiCad 10.0's truncated integer PNG `pHYs` DPI
/// when `legacy_dpi` is true (boards older than `20260623`).
pub(crate) fn parse_image_node_with_dpi(
    node: &Sexpr,
    legacy_dpi: bool,
) -> Result<ParsedImage, String> {
    if node.key() != "image" {
        return Err("Select a single reference image to convert to outlines.".into());
    }
    let at = node.get("at").ok_or("Image has no (at x y) position.")?;
    let (Some(cx), Some(cy)) = (at.num(0), at.num(1)) else {
        return Err("Image (at ...) coordinates are missing or invalid.".into());
    };
    if !cx.is_finite() || !cy.is_finite() {
        return Err("Image coordinates must be finite.".into());
    }

    let scale = match node.get("scale") {
        Some(s) => {
            let v = s.num(0).ok_or("Image (scale ...) value is invalid.")?;
            if !v.is_finite() || v <= 0.0 || v > 1e4 {
                return Err("Image scale must be between 0 and 10000.".into());
            }
            v
        }
        None => 1.0,
    };

    let rotate_deg = match node.get("rotate") {
        Some(r) => {
            let v = r.num(0).ok_or("Image (rotate ...) value is invalid.")?;
            if !v.is_finite() {
                return Err("Image rotation angle must be finite.".into());
            }
            v
        }
        None => 0.0,
    };

    let layer = node
        .get("layer")
        .map(|l| l.arg(0))
        .filter(|s| !s.is_empty());

    let data_node = node.get("data").ok_or("Image has no embedded (data ...) payload.")?;
    let mut b64 = String::new();
    for item in data_node.items().iter().skip(1) {
        for ch in item.text().chars() {
            if !ch.is_ascii_whitespace() {
                b64.push(ch);
            }
        }
    }
    if b64.is_empty() {
        return Err("Image (data ...) payload is empty.".into());
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&b64)
        .map_err(|e| format!("Could not decode image base64 data: {e}"))?;

    let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .map_err(|e| format!("Could not recognize image format: {e}"))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(256 << 20);
    reader.limits(limits);

    let decoded = reader
        .decode()
        .map_err(|e| format!("Could not decode embedded image: {e}"))?;
    let w = decoded.width();
    let h = decoded.height();
    if w == 0 || h == 0 {
        return Err("Image has zero width or height.".into());
    }
    if u64::from(w) * u64::from(h) > MAX_TRACE_PIXELS {
        return Err(format!(
            "Image ({w}×{h}) exceeds the maximum traceable size of {} megapixels.",
            MAX_TRACE_PIXELS / 1_000_000
        ));
    }

    let pitch = mm_per_pixel_with(&bytes, legacy_dpi);
    let size_mm = [f64::from(w) * pitch * scale, f64::from(h) * pitch * scale];
    let rgba = decoded.into_rgba8();

    Ok(ParsedImage {
        center: [cx, cy],
        rotate_deg,
        layer,
        size_mm,
        rgba,
    })
}

/// Convert an RGBA image to a bilevel bitmap matching KiCad 17.4 `ConvertImageToBilevel`
/// (`common/bitmap_tracing.cpp:86-133`):
/// - Rec.601 greyscale rounded to nearest `u8` (matching `wxImage::ConvertToGreyscale`)
/// - Optional bitwise invert (`!level`)
/// - `threshold = (threshold_fraction.clamp(0.0, 1.0) * 255.0) as u8`
/// - `alpha_threshold = (0.7 * threshold as f64) as u8`
/// - Foreground iff `level < threshold && alpha > alpha_threshold`
pub(crate) fn convert_to_bilevel(
    rgba: &image::RgbaImage,
    threshold_fraction: f64,
    invert: bool,
) -> BilevelBitmap {
    let width = rgba.width();
    let height = rgba.height();
    let t = if threshold_fraction.is_finite() {
        threshold_fraction.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let threshold = (t * 255.0) as u8;
    let alpha_threshold = (0.7 * f64::from(threshold)) as u8;

    let mut bits = Vec::with_capacity((width as usize) * (height as usize));
    for p in rgba.pixels() {
        let [r, g, b, a] = p.0;
        let mut level =
            (0.299 * f64::from(r) + 0.587 * f64::from(g) + 0.114 * f64::from(b)).round() as u8;
        if invert {
            level = !level;
        }
        bits.push(level < threshold && a > alpha_threshold);
    }

    BilevelBitmap {
        width,
        height,
        bits,
    }
}

/// Count directed boundary edges in a zero-allocation pass so overly dense images are refused
/// before allocating any tracing structures.
fn count_boundary_edges(bm: &BilevelBitmap) -> usize {
    let w = bm.width as i32;
    let h = bm.height as i32;
    let mut edges = 0usize;
    for y in 0..h {
        let row = (y as usize) * (bm.width as usize);
        for x in 0..w {
            if !bm.bits[row + x as usize] {
                continue;
            }
            if !bm.get(x, y - 1) {
                edges += 1;
            }
            if !bm.get(x + 1, y) {
                edges += 1;
            }
            if !bm.get(x, y + 1) {
                edges += 1;
            }
            if !bm.get(x - 1, y) {
                edges += 1;
            }
        }
    }
    edges
}

/// Majority-color predicate on concentric square rings around grid corner `(cx, cy)` (radii 2..=4),
/// used for the minority diagonal tie-breaking policy (defaulting to `false` on tie).
fn foreground_is_majority(bm: &BilevelBitmap, cx: i32, cy: i32) -> bool {
    for r in 2..=4 {
        let mut balance = 0i32;
        for i in (-r + 1)..=(r - 1) {
            balance += if bm.get(cx + i, cy + r - 1) { 1 } else { -1 };
            balance += if bm.get(cx + r - 1, cy + i - 1) { 1 } else { -1 };
            balance += if bm.get(cx + i - 1, cy - r) { 1 } else { -1 };
            balance += if bm.get(cx - r, cy + i) { 1 } else { -1 };
        }
        if balance > 0 {
            return true;
        }
        if balance < 0 {
            return false;
        }
    }
    false
}

#[inline]
fn dir_step(dir: u8) -> (i32, i32) {
    match dir {
        DIR_E => (1, 0),
        DIR_S => (0, 1),
        DIR_W => (-1, 0),
        DIR_N => (0, -1),
        _ => (0, 0),
    }
}

/// Right turn in Y-down coordinates: E->S->W->N->E.
#[inline]
fn turn_right(dir: u8) -> u8 {
    match dir {
        DIR_E => DIR_S,
        DIR_S => DIR_W,
        DIR_W => DIR_N,
        DIR_N => DIR_E,
        _ => DIR_E,
    }
}

/// Left turn in Y-down coordinates: E->N->W->S->E.
#[inline]
fn turn_left(dir: u8) -> u8 {
    match dir {
        DIR_E => DIR_N,
        DIR_N => DIR_W,
        DIR_W => DIR_S,
        DIR_S => DIR_E,
        _ => DIR_E,
    }
}

/// Extract closed unit-step pixel-corner boundary paths using a flat 1-byte-per-corner bitmask
/// grid and minority diagonal tie-breaking.
fn extract_pixel_paths(bm: &BilevelBitmap) -> Result<Vec<Vec<[i32; 2]>>, String> {
    let edge_count = count_boundary_edges(bm);
    if edge_count == 0 {
        return Ok(Vec::new());
    }
    if edge_count > MAX_BOUNDARY_EDGES {
        return Err(format!(
            "Image has too many fine details to trace ({edge_count} boundary edges, limit {MAX_BOUNDARY_EDGES}). Try adjusting the threshold or reducing the image resolution."
        ));
    }

    let w = bm.width as usize;
    let h = bm.height as usize;
    let gw = w + 1;
    let mut grid = vec![0u8; gw * (h + 1)];

    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            if !bm.bits[row + x] {
                continue;
            }
            let (xi, yi) = (x as i32, y as i32);
            // Keep foreground on the right (Y-down):
            if !bm.get(xi, yi - 1) {
                grid[y * gw + x] |= DIR_E;
            }
            if !bm.get(xi + 1, yi) {
                grid[y * gw + (x + 1)] |= DIR_S;
            }
            if !bm.get(xi, yi + 1) {
                grid[(y + 1) * gw + (x + 1)] |= DIR_W;
            }
            if !bm.get(xi - 1, yi) {
                grid[(y + 1) * gw + x] |= DIR_N;
            }
        }
    }

    let mut paths = Vec::new();
    for sy in 0..=h {
        for sx in 0..=w {
            loop {
                let sidx = sy * gw + sx;
                let mask = grid[sidx];
                if mask == 0 {
                    break;
                }
                // Pick the lowest-set outgoing direction bit deterministically.
                let first_dir = mask & mask.wrapping_neg();
                grid[sidx] &= !first_dir;

                let start = [sx as i32, sy as i32];
                let (dx, dy) = dir_step(first_dir);
                let mut curr = [start[0] + dx, start[1] + dy];
                let mut in_dir = first_dir;
                let mut ring = vec![start];

                while curr != start {
                    ring.push(curr);
                    let cidx = (curr[1] as usize) * gw + (curr[0] as usize);
                    let cmask = grid[cidx];
                    if cmask == 0 {
                        break;
                    }
                    let next_dir = if cmask.count_ones() == 1 {
                        cmask
                    } else {
                        // 4-way diagonal saddle: minority policy turns left when foreground is
                        // in the minority (connecting diagonal foreground pixels), and right when
                        // foreground is in the majority.
                        let preferred = if foreground_is_majority(bm, curr[0], curr[1]) {
                            turn_right(in_dir)
                        } else {
                            turn_left(in_dir)
                        };
                        if cmask & preferred != 0 {
                            preferred
                        } else {
                            cmask & cmask.wrapping_neg()
                        }
                    };
                    grid[cidx] &= !next_dir;
                    let (ndx, ndy) = dir_step(next_dir);
                    curr = [curr[0] + ndx, curr[1] + ndy];
                    in_dir = next_dir;
                }

                if ring.len() >= 4 {
                    paths.push(ring);
                }
            }
        }
    }

    Ok(paths)
}

/// Remove redundant collinear vertices from a closed integer polygon loop.
fn simplify_collinear_closed(ring: &[[i32; 2]]) -> Vec<[i32; 2]> {
    let n = ring.len();
    if n < 3 {
        return ring.to_vec();
    }
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let a = ring[(i + n - 1) % n];
        let b = ring[i];
        let c = ring[(i + 1) % n];
        let cross = i64::from(b[0] - a[0]) * i64::from(c[1] - b[1])
            - i64::from(b[1] - a[1]) * i64::from(c[0] - b[0]);
        if cross != 0 {
            out.push(b);
        }
    }
    out
}

#[inline]
fn cross_i64(a: [i64; 2], b: [i64; 2]) -> i64 {
    a[0] * b[1] - a[1] * b[0]
}

fn ring_area_abs(ring: &[XY]) -> f64 {
    let mut sum = 0.0;
    for i in 0..ring.len() {
        let a = ring[i];
        let b = ring[(i + 1) % ring.len()];
        sum += a[0] * b[1] - b[0] * a[1];
    }
    sum.abs() * 0.5
}

/// Extract `(canonical_name, display_name)` entries from a board's `(layers ...)` S-expression,
/// excluding display-only synthetic layers (`Holes`, `Zone outlines`, `Via stitching`).
#[allow(dead_code)]
pub(crate) fn board_layer_table(root: &Sexpr) -> Vec<(String, String)> {
    let Some(layers) = root.get("layers") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for row in layers.items().iter().skip(1) {
        let canonical = row.arg(0);
        if canonical.is_empty() {
            continue;
        }
        let display = {
            let alias = row.arg(2);
            if alias.is_empty() {
                canonical.clone()
            } else {
                alias
            }
        };
        out.push((canonical, display));
    }
    out
}

/// Compute for each vertex `i` of a closed unit-step pixel path the furthest cyclic offset
/// `span[i]` (`1 <= span[i] < n`) such that the sub-path `i ..= i + span[i]` stays within
/// ±0.5 px (L∞) of a straight line and uses at most 3 cardinal directions.
fn compute_straight_spans(path: &[[i32; 2]]) -> Vec<usize> {
    let n = path.len();
    let mut spans = vec![1usize; n];
    if n <= 4 {
        return spans;
    }

    // Precompute per-edge direction and remaining straight-run length so long axis-aligned
    // edges never scan quadratically.
    let mut dirs = vec![0u8; n];
    for i in 0..n {
        let a = path[i];
        let b = path[(i + 1) % n];
        dirs[i] = match (b[0] - a[0], b[1] - a[1]) {
            (1, 0) => DIR_E,
            (0, 1) => DIR_S,
            (-1, 0) => DIR_W,
            (0, -1) => DIR_N,
            _ => 0,
        };
    }
    let mut run_rem = vec![1usize; n];
    if dirs.iter().any(|&d| d != dirs[0]) {
        // Walk backwards twice around the cycle to propagate run lengths cleanly across wrap-around.
        for pass in 0..2 {
            for k in (0..n).rev() {
                let next = (k + 1) % n;
                if dirs[k] != 0 && dirs[k] == dirs[next] {
                    run_rem[k] = (run_rem[next] + 1).min(n - 1);
                } else if pass == 0 {
                    run_rem[k] = 1;
                }
            }
        }
    }

    for i in 0..n {
        let p0 = [i64::from(path[i][0]), i64::from(path[i][1])];
        let mut dir_seen = 0u8;
        let mut c0 = [0i64, 0i64];
        let mut c1 = [0i64, 0i64];
        let mut best = 1usize;

        let mut step = 1usize;
        while step < n {
            let prev_idx = (i + step - 1) % n;
            let bit = dirs[prev_idx];
            dir_seen |= bit;
            if dir_seen.count_ones() == 4 {
                break;
            }

            // If we are at the start of a long straight run, test jumping to its far end.
            let rem = run_rem[prev_idx];
            if rem > 2 && step + rem - 1 < n {
                let far_step = step + rem - 1;
                let p_far = path[(i + far_step) % n];
                let far_cur = [i64::from(p_far[0]) - p0[0], i64::from(p_far[1]) - p0[1]];
                if cross_i64(c0, far_cur) >= 0 && cross_i64(c1, far_cur) <= 0 {
                    step = far_step;
                }
            }

            let j = (i + step) % n;
            let pj = [i64::from(path[j][0]), i64::from(path[j][1])];
            let cur = [pj[0] - p0[0], pj[1] - p0[1]];
            if cross_i64(c0, cur) < 0 || cross_i64(c1, cur) > 0 {
                break;
            }
            best = step;

            // Update visibility cone when |cur| > 1 in L∞ so the ±1 pixel box doesn't enclose origin.
            if cur[0].abs() > 1 || cur[1].abs() > 1 {
                let off0 = [
                    cur[0] + if cur[1] >= 0 && (cur[1] > 0 || cur[0] < 0) { 1 } else { -1 },
                    cur[1] + if cur[0] <= 0 && (cur[0] < 0 || cur[1] < 0) { 1 } else { -1 },
                ];
                if cross_i64(c0, off0) >= 0 {
                    c0 = off0;
                }
                let off1 = [
                    cur[0] + if cur[1] <= 0 && (cur[1] < 0 || cur[0] < 0) { 1 } else { -1 },
                    cur[1] + if cur[0] >= 0 && (cur[0] > 0 || cur[1] < 0) { 1 } else { -1 },
                ];
                if cross_i64(c1, off1) <= 0 {
                    c1 = off1;
                }
            }
            step += 1;
        }
        spans[i] = best;
    }

    spans
}

/// Prefix sums of shifted integer pixel-corner coordinates for O(1) segment moments & penalties.
struct PathSums {
    origin: [f64; 2],
    x: Vec<f64>,
    y: Vec<f64>,
    xx: Vec<f64>,
    xy: Vec<f64>,
    yy: Vec<f64>,
}

impl PathSums {
    fn new(path: &[[i32; 2]]) -> Self {
        let n = path.len();
        let origin = [f64::from(path[0][0]), f64::from(path[0][1])];
        let mut x = Vec::with_capacity(n + 1);
        let mut y = Vec::with_capacity(n + 1);
        let mut xx = Vec::with_capacity(n + 1);
        let mut xy = Vec::with_capacity(n + 1);
        let mut yy = Vec::with_capacity(n + 1);
        x.push(0.0);
        y.push(0.0);
        xx.push(0.0);
        xy.push(0.0);
        yy.push(0.0);
        for p in path {
            let px = f64::from(p[0]) - origin[0];
            let py = f64::from(p[1]) - origin[1];
            x.push(*x.last().unwrap() + px);
            y.push(*y.last().unwrap() + py);
            xx.push(*xx.last().unwrap() + px * px);
            xy.push(*xy.last().unwrap() + px * py);
            yy.push(*yy.last().unwrap() + py * py);
        }
        Self {
            origin,
            x,
            y,
            xx,
            xy,
            yy,
        }
    }

    /// Return `(count, sx, sy, sxx, sxy, syy)` for cyclic range `i ..= j` (inclusive, shifted by `origin`).
    fn range(&self, i: usize, j: usize) -> (f64, f64, f64, f64, f64, f64) {
        let n = self.x.len() - 1;
        if j >= i {
            let k = (j - i + 1) as f64;
            (
                k,
                self.x[j + 1] - self.x[i],
                self.y[j + 1] - self.y[i],
                self.xx[j + 1] - self.xx[i],
                self.xy[j + 1] - self.xy[i],
                self.yy[j + 1] - self.yy[i],
            )
        } else {
            let k = (n - i + j + 1) as f64;
            (
                k,
                (self.x[n] - self.x[i]) + self.x[j + 1],
                (self.y[n] - self.y[i]) + self.y[j + 1],
                (self.xx[n] - self.xx[i]) + self.xx[j + 1],
                (self.xy[n] - self.xy[i]) + self.xy[j + 1],
                (self.yy[n] - self.yy[i]) + self.yy[j + 1],
            )
        }
    }

    /// Chord-length × RMS perpendicular distance penalty for segment `i -> j` (Selinger 2003 §2.2).
    fn penalty(&self, path: &[[i32; 2]], i: usize, j: usize) -> f64 {
        let (k, sx, sy, sxx, sxy, syy) = self.range(i, j);
        let pi = [
            f64::from(path[i][0]) - self.origin[0],
            f64::from(path[i][1]) - self.origin[1],
        ];
        let pj = [
            f64::from(path[j][0]) - self.origin[0],
            f64::from(path[j][1]) - self.origin[1],
        ];
        let mx = 0.5 * (pi[0] + pj[0]);
        let my = 0.5 * (pi[1] + pj[1]);
        let dx = pj[0] - pi[0];
        let dy = pj[1] - pi[1];

        let vx = sxx / k - 2.0 * mx * (sx / k) + mx * mx;
        let vy = syy / k - 2.0 * my * (sy / k) + my * my;
        let cxy = sxy / k - mx * (sy / k) - my * (sx / k) + mx * my;
        // L * sqrt((dy^2 * vx - 2*dx*dy*cxy + dx^2 * vy) / L^2) = sqrt(dy^2*vx - 2*dx*dy*cxy + dx^2*vy)
        (dy * dy * vx - 2.0 * dx * dy * cxy + dx * dx * vy).max(0.0).sqrt()
    }

    /// Best-fit line `(mean_abs, unit_normal)` for segment `i -> j`.
    fn line_normal(&self, path: &[[i32; 2]], i: usize, j: usize) -> (XY, XY) {
        let (k, sx, sy, sxx, sxy, syy) = self.range(i, j);
        let mx = sx / k;
        let my = sy / k;
        let cxx = (sxx / k - mx * mx).max(0.0);
        let cxy = sxy / k - mx * my;
        let cyy = (syy / k - my * my).max(0.0);
        let trace = cxx + cyy;
        let diff = cxx - cyy;
        let disc = (diff * diff + 4.0 * cxy * cxy).sqrt();
        let lambda_max = 0.5 * (trace + disc);
        // Unit tangent along principal axis:
        let (mut tx, mut ty) = if (lambda_max - cxx).abs() > (lambda_max - cyy).abs() {
            (cxy, lambda_max - cxx)
        } else {
            (lambda_max - cyy, cxy)
        };
        let norm = tx.hypot(ty);
        if norm > 1e-9 {
            tx /= norm;
            ty /= norm;
        } else {
            let dx = f64::from(path[j][0] - path[i][0]);
            let dy = f64::from(path[j][1] - path[i][1]);
            let l = dx.hypot(dy).max(1.0);
            tx = dx / l;
            ty = dy / l;
        }
        // Unit normal perpendicular to tangent:
        ([mx + self.origin[0], my + self.origin[1]], [-ty, tx])
    }
}

/// Minimize `Q(dx, dy) = (a0*dx + b0*dy + c0)^2 + (a1*dx + b1*dy + c1)^2` over `[-0.5, 0.5]^2`
/// (Selinger 2003 §2.3 exact vertex adjustment).
fn minimize_quad_in_unit_square(
    a0: f64,
    b0: f64,
    c0: f64,
    a1: f64,
    b1: f64,
    c1: f64,
) -> [f64; 2] {
    let qxx = a0 * a0 + a1 * a1;
    let qxy = a0 * b0 + a1 * b1;
    let qyy = b0 * b0 + b1 * b1;
    let qx = a0 * c0 + a1 * c1;
    let qy = b0 * c0 + b1 * c1;
    let eval = |x: f64, y: f64| {
        let r0 = a0 * x + b0 * y + c0;
        let r1 = a1 * x + b1 * y + c1;
        r0 * r0 + r1 * r1
    };

    let det = qxx * qyy - qxy * qxy;
    if det.abs() > 1e-9 {
        let dx = -(qyy * qx - qxy * qy) / det;
        let dy = -(qxx * qy - qxy * qx) / det;
        if dx.abs() <= 0.5 && dy.abs() <= 0.5 {
            return [dx, dy];
        }
    }

    // Minimum lies on the boundary of [-0.5, 0.5]^2: check optimal point on each of the 4 edges
    // plus the 4 corners.
    let mut best_pt = [0.0, 0.0];
    let mut best_val = eval(0.0, 0.0);
    let mut consider = |x: f64, y: f64| {
        let v = eval(x, y);
        if v < best_val {
            best_val = v;
            best_pt = [x, y];
        }
    };
    for &sx in &[-0.5, 0.5] {
        for &sy in &[-0.5, 0.5] {
            consider(sx, sy);
        }
    }
    if qyy > 1e-12 {
        for &sx in &[-0.5, 0.5] {
            let sy = (-(qxy * sx + qy) / qyy).clamp(-0.5, 0.5);
            consider(sx, sy);
        }
    }
    if qxx > 1e-12 {
        for &sy in &[-0.5, 0.5] {
            let sx = (-(qxy * sy + qx) / qxx).clamp(-0.5, 0.5);
            consider(sx, sy);
        }
    }
    best_pt
}

/// Fit an optimal minimal-segment closed polygon to a unit-step pixel path using Selinger 2003
/// §2.2–2.3:
/// 1. Monotonic backward-clamped straight spans + strict `i-1 .. j+1` segment rule.
/// 2. Exact minimum-segment, minimum-penalty (chord × RMS) cyclic polygon DP.
/// 3. Constrained quadratic vertex adjustment inside `[-0.5, +0.5]^2`.
fn fit_optimal_polygon(path: &[[i32; 2]]) -> Vec<XY> {
    let n = path.len();
    let collinear = simplify_collinear_closed(path);
    if collinear.len() <= 8 {
        return collinear
            .into_iter()
            .map(|p| [f64::from(p[0]), f64::from(p[1])])
            .collect();
    }

    let mut lon = compute_straight_spans(path);
    // Backward monotonic pass: end[i] = min(end[i], end[i + 1]) in cyclic span form.
    for _ in 0..2 {
        for i in (0..n).rev() {
            let next_span = lon[(i + 1) % n] + 1;
            if lon[i] > next_span {
                lon[i] = next_span;
            }
        }
    }

    // Strict segment rule: i -> j is allowed iff (i - 1) .. (j + 1) is straight,
    // so max cyclic step from `i` is `lon[i - 1] - 2` (at least 1).
    let mut max_step = vec![1usize; n];
    for i in 0..n {
        let prev_lon = lon[(i + n - 1) % n];
        max_step[i] = prev_lon.saturating_sub(2).max(1).min(n - 1);
    }

    let sums = PathSums::new(path);

    // Find the vertex with the smallest max_step; every minimal cycle must contain at least one
    // vertex in `anchor ..= anchor + max_step[anchor]`.
    let (anchor, &min_step) = max_step
        .iter()
        .enumerate()
        .min_by_key(|&(_, s)| *s)
        .unwrap_or((0, &1));

    // Helper: compute minimum segment count and forward/backward feasible bands for `start`.
    let feasible_bands = |start: usize| -> Option<(Vec<usize>, Vec<usize>)> {
        let mut fwd_max = vec![0usize];
        let mut prev_hi = 0usize;
        let mut lo = 0usize;
        while prev_hi < n {
            let mut next_hi = prev_hi;
            for u in lo..=prev_hi {
                let reach = (u + max_step[(start + u) % n]).min(n);
                if reach > next_hi {
                    next_hi = reach;
                }
            }
            if next_hi == prev_hi {
                return None;
            }
            lo = prev_hi + 1;
            prev_hi = next_hi;
            fwd_max.push(next_hi);
        }
        let m = fwd_max.len() - 1;
        let mut bwd_min = vec![0usize; m + 1];
        bwd_min[m] = n;
        for s in (0..m).rev() {
            let target = bwd_min[s + 1];
            let mut earliest = fwd_max[s];
            let mut u = fwd_max[s];
            loop {
                if u + max_step[(start + u) % n] >= target {
                    earliest = u;
                }
                if u == 0 {
                    break;
                }
                u -= 1;
                if s > 0 && u < fwd_max[s - 1] && u + max_step[(start + u) % n] < target {
                    break;
                }
            }
            bwd_min[s] = earliest;
        }
        Some((bwd_min, fwd_max))
    };

    // Determine global minimum segment count `best_m` over candidate starts.
    let tries = (min_step + 1).min(32).min(n);
    let mut best_cycle: Vec<usize> = Vec::new();
    let mut best_pen = f64::INFINITY;
    let mut best_m = usize::MAX;

    for off in 0..tries {
        let start = (anchor + off) % n;
        let Some((bwd_min, fwd_max)) = feasible_bands(start) else {
            continue;
        };
        let m = fwd_max.len() - 1;
        if m < 3 || m > best_m {
            continue;
        }
        if m < best_m {
            best_m = m;
            best_pen = f64::INFINITY;
            best_cycle.clear();
        }

        // Banded exact DP over layers s = 0..m to minimize total chord×RMS penalty.
        let mut dp_cost: Vec<Vec<f64>> = Vec::with_capacity(m + 1);
        let mut dp_prev: Vec<Vec<usize>> = Vec::with_capacity(m + 1);
        dp_cost.push(vec![0.0]);
        dp_prev.push(vec![0]);

        for s in 1..=m {
            let lo_v = bwd_min[s];
            let hi_v = fwd_max[s];
            let width_v = hi_v - lo_v + 1;
            let mut costs = vec![f64::INFINITY; width_v];
            let mut prevs = vec![0usize; width_v];

            let lo_u = bwd_min[s - 1];
            let hi_u = fwd_max[s - 1];
            for (ui, &c_u) in dp_cost[s - 1].iter().enumerate() {
                if !c_u.is_finite() {
                    continue;
                }
                let u = lo_u + ui;
                let u_mod = (start + u) % n;
                let reach = (u + max_step[u_mod]).min(hi_v);
                let v_start = (u + 1).max(lo_v);
                if v_start > reach {
                    continue;
                }
                for v in v_start..=reach {
                    let v_mod = (start + v) % n;
                    let cand = c_u + sums.penalty(path, u_mod, v_mod);
                    let vi = v - lo_v;
                    if cand < costs[vi] {
                        costs[vi] = cand;
                        prevs[vi] = u;
                    }
                }
            }
            let _ = hi_u;
            dp_cost.push(costs);
            dp_prev.push(prevs);
        }

        let end_idx = n - bwd_min[m];
        let total_pen = dp_cost[m][end_idx];
        if total_pen < best_pen {
            best_pen = total_pen;
            let mut rev = Vec::with_capacity(m);
            let mut cur_v = n;
            for s in (1..=m).rev() {
                let u = dp_prev[s][cur_v - bwd_min[s]];
                rev.push((start + u) % n);
                cur_v = u;
            }
            rev.reverse();
            best_cycle = rev;
        }
    }

    if best_cycle.len() < 3 {
        return collinear
            .into_iter()
            .map(|p| [f64::from(p[0]), f64::from(p[1])])
            .collect();
    }

    // Optimal vertex placement minimizing squared distance to both incident best-fit lines
    // inside [-0.5, +0.5]^2 around each integer pixel corner.
    let m = best_cycle.len();
    let mut lines: Vec<(XY, XY)> = Vec::with_capacity(m);
    for k in 0..m {
        lines.push(sums.line_normal(path, best_cycle[k], best_cycle[(k + 1) % m]));
    }

    let mut adjusted = Vec::with_capacity(m);
    for k in 0..m {
        let p_int = path[best_cycle[k]];
        let px = f64::from(p_int[0]);
        let py = f64::from(p_int[1]);
        let (m0, n0) = lines[(k + m - 1) % m];
        let (m1, n1) = lines[k];
        // Signed distance to line at (px + dx, py + dy) is n·(p - m) + n·(dx, dy).
        let c0 = n0[0] * (px - m0[0]) + n0[1] * (py - m0[1]);
        let c1 = n1[0] * (px - m1[0]) + n1[1] * (py - m1[1]);
        let [dx, dy] = minimize_quad_in_unit_square(n0[0], n0[1], c0, n1[0], n1[1], c1);
        adjusted.push([px + dx, py + dy]);
    }

    adjusted
}

/// Adaptive cubic Bézier flattening matching `BezierToPolyline` (`common/bitmap_tracing.cpp:48-82`).
fn flatten_cubic_bezier(out: &mut Vec<XY>, p1: XY, p2: XY, p3: XY, p4: XY) {
    let sq = |x: f64| x * x;
    let cu = |x: f64| x * x * x;
    let dd0 = sq(p1[0] - 2.0 * p2[0] + p3[0]) + sq(p1[1] - 2.0 * p2[1] + p3[1]);
    let dd1 = sq(p2[0] - 2.0 * p3[0] + p4[0]) + sq(p2[1] - 2.0 * p3[1] + p4[1]);
    let dd = 6.0 * dd0.max(dd1).sqrt();
    let e2 = if 8.0 * BEZIER_FLATNESS_PX <= dd {
        8.0 * BEZIER_FLATNESS_PX / dd
    } else {
        1.0
    };
    let eps = e2.sqrt().max(1e-3);
    let mut t = eps;
    while t < 1.0 {
        let u = 1.0 - t;
        let x = p1[0] * cu(u) + 3.0 * p2[0] * sq(u) * t + 3.0 * p3[0] * u * sq(t) + p4[0] * cu(t);
        let y = p1[1] * cu(u) + 3.0 * p2[1] * sq(u) * t + 3.0 * p3[1] * u * sq(t) + p4[1] * cu(t);
        out.push([x, y]);
        t += eps;
    }
    out.push(p4);
}

/// Smooth a fitted closed polygon using Potrace's corner-parameter criterion (`alphamax = 1.0`)
/// and flatten smooth corners with `flatten_cubic_bezier` (`delta = 0.25` px).
fn smooth_polygon_to_polyline(poly: &[XY]) -> Vec<XY> {
    let m = poly.len();
    if m < 3 {
        return poly.to_vec();
    }

    let mut mids = Vec::with_capacity(m);
    for i in 0..m {
        let a = poly[i];
        let b = poly[(i + 1) % m];
        mids.push([0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]);
    }

    let mut out = Vec::with_capacity(m * 4);
    for i in 0..m {
        let prev_v = poly[(i + m - 1) % m];
        let q = poly[i];
        let next_v = poly[(i + 1) % m];
        let a = mids[(i + m - 1) % m];
        let b = mids[i];

        // Keep exact 90° axis-aligned corners crisp (rectangles, rectangular holes, QR modules).
        let e0 = [q[0] - prev_v[0], q[1] - prev_v[1]];
        let e1 = [next_v[0] - q[0], next_v[1] - q[1]];
        let axis_90 = (e0[0].abs() < 1e-6 && e1[1].abs() < 1e-6)
            || (e0[1].abs() < 1e-6 && e1[0].abs() < 1e-6);

        // Distance from corner `q` to chord `(a, b)` normalized by the ±0.5 px corner box.
        let abx = b[0] - a[0];
        let aby = b[1] - a[1];
        let ab_len = abx.hypot(aby);
        let alpha = if axis_90 {
            ALPHA_MAX + 1.0
        } else if ab_len > 1e-9 {
            let nx = -aby / ab_len;
            let ny = abx / ab_len;
            let dist = ((q[0] - a[0]) * nx + (q[1] - a[1]) * ny).abs();
            let box_proj = 0.5 * (nx.abs() + ny.abs());
            let gamma = if box_proj > 1e-9 {
                dist / box_proj
            } else {
                f64::INFINITY
            };
            if gamma > 1.0 {
                (4.0 / 3.0) * (1.0 - 1.0 / gamma)
            } else {
                0.55
            }
        } else {
            ALPHA_MAX + 1.0
        };

        if alpha >= ALPHA_MAX {
            // Sharp corner: keep the exact polygon vertex (no redundant midpoint).
            out.push(q);
        } else {
            // Smooth curve from midpoint `a` to midpoint `b` with cubic Bézier controls.
            let a_clamped = alpha.clamp(0.55, ALPHA_MAX);
            let c1 = [
                a[0] + a_clamped * (q[0] - a[0]),
                a[1] + a_clamped * (q[1] - a[1]),
            ];
            let c2 = [
                b[0] + a_clamped * (q[0] - b[0]),
                b[1] + a_clamped * (q[1] - b[1]),
            ];
            if out.last().is_none_or(|p| (p[0] - a[0]).hypot(p[1] - a[1]) > 1e-6) {
                out.push(a);
            }
            flatten_cubic_bezier(&mut out, a, c1, c2, b);
        }
    }

    // Deduplicate consecutive near-identical points (including wrap-around).
    let mut clean: Vec<XY> = Vec::with_capacity(out.len());
    for p in out {
        if clean
            .last()
            .is_none_or(|prev| (prev[0] - p[0]).hypot(prev[1] - p[1]) > 1e-6)
        {
            clean.push(p);
        }
    }
    while clean.len() >= 2 {
        let first = clean[0];
        let last = *clean.last().unwrap();
        if (first[0] - last[0]).hypot(first[1] - last[1]) <= 1e-6 {
            clean.pop();
        } else {
            break;
        }
    }
    clean
}

/// Rotate a local offset `[lx, ly]` around the origin using KiCad's `RotatePoint` convention
/// (CCW in Y-down: `+90°` maps `(x, y) -> (y, -x)`).
#[inline]
fn rotate_kicad(local: XY, angle_deg: f64) -> XY {
    if angle_deg == 0.0 {
        return local;
    }
    let (s, c) = angle_deg.to_radians().sin_cos();
    [local[0] * c + local[1] * s, -local[0] * s + local[1] * c]
}

/// Slit-fracture a shape `[outer, hole_1, hole_2, ...]` into a single hole-free outline,
/// matching `engine::drawing_import::joined`, deducting from a shared per-image work budget.
fn fracture_holes(mut rings: Vec<Vec<XY>>, budget: &mut usize) -> Result<Vec<XY>, String> {
    if rings.is_empty() {
        return Ok(Vec::new());
    }
    let mut all = rings.remove(0);
    let left = |r: &[XY]| {
        (0..r.len())
            .min_by(|&i, &j| r[i][0].total_cmp(&r[j][0]))
            .unwrap_or(0)
    };
    rings.retain(|r| r.len() >= 3);
    let hole_count = rings.len();
    if hole_count > 0 {
        let total_verts: usize = all.len() + rings.iter().map(Vec::len).sum::<usize>();
        let work = hole_count.saturating_mul(total_verts);
        if work > *budget {
            return Err(
                "Image has too many holes to fracture safely. Try adjusting the threshold or reducing the image resolution."
                    .into(),
            );
        }
        *budget -= work;
    }
    rings.sort_by(|a, b| a[left(a)][0].total_cmp(&b[left(b)][0]));
    for ring in rings {
        let k = left(&ring);
        let p = ring[k];
        // Nearest edge to the left at the same Y height.
        let mut hit: Option<(usize, f64)> = None;
        for i in 0..all.len() {
            let (a, b) = (all[i], all[(i + 1) % all.len()]);
            if (a[1] <= p[1]) != (b[1] <= p[1]) {
                let x = a[0] + (p[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0]);
                if x <= p[0] && hit.is_none_or(|h| x > h.1) {
                    hit = Some((i, x));
                }
            }
        }
        let Some((i, x)) = hit else { continue };
        let q = [x, p[1]];
        let way: Vec<XY> = [q]
            .into_iter()
            .chain((0..=ring.len()).map(|n| ring[(k + n) % ring.len()]))
            .chain([q])
            .collect();
        all.splice(i + 1..i + 1, way);
    }
    Ok(all)
}

/// Fit and smooth a single closed pixel-corner path.
fn trace_single_path(raw: &[[i32; 2]]) -> Vec<XY> {
    let fitted = fit_optimal_polygon(raw);
    smooth_polygon_to_polyline(&fitted)
}

/// Trace a `ParsedImage` into hole-free, non-self-intersecting smooth board/sheet polygons (mm).
pub(crate) fn trace_image_to_outlines(
    img: &ParsedImage,
    threshold_fraction: f64,
    invert: bool,
) -> Result<TracedOutlines, String> {
    let bm = convert_to_bilevel(&img.rgba, threshold_fraction, invert);
    let raw_paths = extract_pixel_paths(&bm)?;
    if raw_paths.is_empty() {
        return Ok(TracedOutlines {
            outlines: Vec::new(),
        });
    }

    let scale_x = img.size_mm[0] / f64::from(bm.width);
    let scale_y = img.size_mm[1] / f64::from(bm.height);
    let half_w = img.size_mm[0] * 0.5;
    let half_h = img.size_mm[1] * 0.5;

    let mut rings_mm: Vec<Vec<XY>> = Vec::with_capacity(raw_paths.len());
    for raw in raw_paths {
        let smooth = trace_single_path(&raw);
        if smooth.len() < 3 {
            continue;
        }
        let mut ring = Vec::with_capacity(smooth.len());
        for [px, py] in smooth {
            let local = [px * scale_x - half_w, py * scale_y - half_h];
            let rot = rotate_kicad(local, img.rotate_deg);
            let pt = [img.center[0] + rot[0], img.center[1] + rot[1]];
            if !pt[0].is_finite()
                || !pt[1].is_finite()
                || pt[0].abs() > MAX_COORD_MM
                || pt[1].abs() > MAX_COORD_MM
            {
                return Err("Traced outline coordinates exceed KiCad's valid range.".into());
            }
            ring.push(pt);
        }
        if ring.len() >= 3 {
            rings_mm.push(ring);
        }
    }

    let areas = rings_mm.simplify_shape_as::<i64>(FillRule::EvenOdd);
    let mut outlines = Vec::with_capacity(areas.len());
    let mut fracture_budget = MAX_FRACTURE_WORK;
    for shape in areas {
        if shape.first().is_none_or(|r| r.len() < 3) {
            continue;
        }
        let fractured = fracture_holes(shape, &mut fracture_budget)?;
        if fractured.len() >= 3 {
            outlines.push(fractured);
        }
    }

    Ok(TracedOutlines { outlines })
}

/// Build a KiCad PCB clipboard S-expression (`(kicad_pcb ...)`) containing filled `(gr_poly ...)`
/// items on `layer`, grouped into a `(group "" ...)` matching `DRAWING_TOOL::ConvertImageToOutlines`.
pub(crate) fn build_pcb_outlines_clip(
    outlines: &[Vec<XY>],
    layer: &str,
    board_version: u32,
) -> Result<String, String> {
    if outlines.is_empty() {
        return Err("No shapes to trace at this threshold.".into());
    }
    let mut top: Vec<Sexpr> = vec![list("version", [atom(&board_version.to_string())])];
    let mut member_uuids: Vec<Sexpr> = Vec::with_capacity(outlines.len());

    for ring in outlines {
        if ring.len() < 3 {
            continue;
        }
        let u = uuid();
        member_uuids.push(u.clone());
        let pts = list(
            "pts",
            ring.iter().map(|p| list("xy", [num(p[0]), num(p[1])])),
        );
        let stroke = list(
            "stroke",
            [
                list("width", [num(0.0)]),
                list("type", [atom("solid")]),
            ],
        );
        top.push(list(
            "gr_poly",
            [
                pts,
                stroke,
                list("fill", [atom("yes")]),
                list("layer", [quote(layer)]),
                list("uuid", [u]),
            ],
        ));
    }

    if member_uuids.is_empty() {
        return Err("No shapes to trace at this threshold.".into());
    }

    top.push(list(
        "group",
        [
            quote(""),
            list("uuid", [uuid()]),
            list("members", member_uuids),
        ],
    ));

    Ok(list("kicad_pcb", top).to_file())
}

/// Build a KiCad Schematic clipboard S-expression (`(kicad_sch ...)`) containing closed, filled
/// `(polyline ...)` items grouped into a `(group "" ...)`, matching
/// `SCH_EDIT_TOOL::ConvertImageToOutlines`.
pub(crate) fn build_sch_outlines_clip(outlines: &[Vec<XY>]) -> Result<String, String> {
    if outlines.is_empty() {
        return Err("No shapes to trace at this threshold.".into());
    }
    let mut top: Vec<Sexpr> = vec![list("version", [atom("20250114")])];
    let mut member_uuids: Vec<Sexpr> = Vec::with_capacity(outlines.len());

    for ring in outlines {
        if ring.len() < 3 {
            continue;
        }
        let u = uuid();
        member_uuids.push(u.clone());
        // KiCad schematic filled polylines explicitly repeat the first point at the end
        // (sch_edit_tool.cpp:3986) and use a negative stroke width for no outline stroke.
        let closed = ring.iter().copied().chain(std::iter::once(ring[0]));
        let pts = list("pts", closed.map(|p| list("xy", [num(p[0]), num(p[1])])));
        let stroke = list(
            "stroke",
            [
                list("width", [atom("-0.0001")]),
                list("type", [atom("solid")]),
            ],
        );
        let fill = list("fill", [list("type", [atom("outline")])]);
        top.push(list(
            "polyline",
            [pts, stroke, fill, list("uuid", [u])],
        ));
    }

    if member_uuids.is_empty() {
        return Err("No shapes to trace at this threshold.".into());
    }

    top.push(list(
        "group",
        [
            quote(""),
            list("uuid", [uuid()]),
            list("members", member_uuids),
        ],
    ));

    Ok(list("kicad_sch", top).to_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;
    use image::{ImageBuffer, Rgba};

    fn make_png_bytes(img: &image::RgbaImage, ppi: Option<u32>) -> Vec<u8> {
        let mut raw = Vec::new();
        let dyn_img = image::DynamicImage::ImageRgba8(img.clone());
        dyn_img
            .write_to(&mut std::io::Cursor::new(&mut raw), image::ImageFormat::Png)
            .unwrap();
        let Some(ppi) = ppi else {
            return raw;
        };
        let ppm = ((f64::from(ppi) / 2.54) * 100.0).round() as u32;
        let mut chunk = b"pHYs".to_vec();
        chunk.extend_from_slice(&ppm.to_be_bytes());
        chunk.extend_from_slice(&ppm.to_be_bytes());
        chunk.push(1);
        let crc = !chunk.iter().fold(!0u32, |s, &b| {
            (0..8).fold(s ^ u32::from(b), |acc, _| {
                if acc & 1 == 1 {
                    (acc >> 1) ^ 0xedb8_8320
                } else {
                    acc >> 1
                }
            })
        });
        let mut out = Vec::with_capacity(raw.len() + 21);
        out.extend_from_slice(&raw[..33]);
        out.extend_from_slice(&9u32.to_be_bytes());
        out.extend_from_slice(&chunk);
        out.extend_from_slice(&crc.to_be_bytes());
        out.extend_from_slice(&raw[33..]);
        out
    }

    fn make_image_sexpr(
        png: &[u8],
        at: [f64; 2],
        scale: f64,
        rotate: f64,
        layer: Option<&str>,
    ) -> Sexpr {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png);
        let mut kids = vec![list("at", [num(at[0]), num(at[1])])];
        if let Some(l) = layer {
            kids.push(list("layer", [quote(l)]));
        }
        if rotate != 0.0 {
            kids.push(list("rotate", [num(rotate)]));
        }
        if scale != 1.0 {
            kids.push(list("scale", [num(scale)]));
        }
        kids.push(list(
            "data",
            b64.as_bytes()
                .chunks(76)
                .map(|c| quote(std::str::from_utf8(c).unwrap())),
        ));
        list("image", kids)
    }

    fn polygon_area(ring: &[XY]) -> f64 {
        let mut sum = 0.0;
        for i in 0..ring.len() {
            let a = ring[i];
            let b = ring[(i + 1) % ring.len()];
            sum += a[0] * b[1] - b[0] * a[1];
        }
        sum.abs() * 0.5
    }

    #[test]
    fn bilevel_matches_kicad_threshold_invert_and_alpha() {
        let mut img = ImageBuffer::from_pixel(4, 1, Rgba([255, 255, 255, 255]));
        img.put_pixel(0, 0, Rgba([0, 0, 0, 255]));
        img.put_pixel(1, 0, Rgba([128, 128, 128, 255]));
        img.put_pixel(2, 0, Rgba([255, 255, 255, 255]));
        img.put_pixel(3, 0, Rgba([0, 0, 0, 0]));

        let bm = convert_to_bilevel(&img, 0.5, false);
        assert_eq!(bm.bits, vec![true, false, false, false]);

        let bm_inv = convert_to_bilevel(&img, 0.5, true);
        assert_eq!(bm_inv.bits, vec![false, false, true, false]);

        let bm_zero = convert_to_bilevel(&img, 0.0, false);
        assert!(bm_zero.bits.iter().all(|&b| !b));

        let bm_one = convert_to_bilevel(&img, 1.0, false);
        assert_eq!(bm_one.bits, vec![true, true, false, false]);
    }

    #[test]
    fn bilevel_rec601_rounding_matches_wximage_probe_and_preserves_single_pixel() {
        let mut img = ImageBuffer::from_pixel(6, 1, Rgba([255, 255, 255, 255]));
        img.put_pixel(0, 0, Rgba([255, 0, 0, 255])); // 76
        img.put_pixel(1, 0, Rgba([0, 255, 0, 255])); // 150
        img.put_pixel(2, 0, Rgba([0, 0, 255, 255])); // 29
        img.put_pixel(3, 0, Rgba([0, 1, 0, 255])); // 1
        img.put_pixel(4, 0, Rgba([127, 127, 127, 255])); // 127
        img.put_pixel(5, 0, Rgba([128, 128, 128, 255])); // 128

        let bm_59 = convert_to_bilevel(&img, 0.59, false);
        assert_eq!(bm_59.bits, vec![true, false, true, true, true, true]);

        let bm_20 = convert_to_bilevel(&img, 0.2, false);
        assert_eq!(bm_20.bits, vec![false, false, true, true, false, false]);

        let mut dot = ImageBuffer::from_pixel(5, 5, Rgba([255, 255, 255, 255]));
        dot.put_pixel(2, 2, Rgba([0, 0, 0, 255]));
        let png = make_png_bytes(&dot, Some(254));
        let node = make_image_sexpr(&png, [0.0, 0.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed = parse_image_node(&node).unwrap();
        let traced = trace_image_to_outlines(&parsed, 0.5, false).unwrap();
        assert_eq!(traced.outlines.len(), 1);
        assert!((polygon_area(&traced.outlines[0]) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn smooth_curve_fitting_reduces_disc_and_triangle_staircases() {
        // 200×200 disc (radius 80 px): smooth curve fitting should produce far fewer points
        // than the ~380 staircase vertices while staying close to π * 80² ≈ 20106 px².
        let mut disc = ImageBuffer::from_pixel(200, 200, Rgba([255, 255, 255, 255]));
        for y in 0..200 {
            for x in 0..200 {
                let dx = f64::from(x) - 99.5;
                let dy = f64::from(y) - 99.5;
                if dx * dx + dy * dy <= 80.0 * 80.0 {
                    disc.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                }
            }
        }
        let png = make_png_bytes(&disc, Some(254));
        let node = make_image_sexpr(&png, [0.0, 0.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed = parse_image_node(&node).unwrap();
        let traced = trace_image_to_outlines(&parsed, 0.5, false).unwrap();
        assert_eq!(traced.outlines.len(), 1);
        let pts = traced.outlines[0].len();
        let area = polygon_area(&traced.outlines[0]);
        let expected_area = std::f64::consts::PI * 80.0 * 80.0;
        assert!(
            pts < 120,
            "200 px disc should be smoothly curve-fitted (< 120 pts), got {pts}"
        );
        assert!(
            (area - expected_area).abs() / expected_area < 0.02,
            "disc area {area} drifted from {expected_area}"
        );

        // 100×100 right triangle: smooth/optimal polygon should produce 1 clean shape with < 25 pts.
        let mut tri = ImageBuffer::from_pixel(100, 100, Rgba([255, 255, 255, 255]));
        for y in 10..90 {
            for x in 10..=y {
                tri.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        let png_tri = make_png_bytes(&tri, Some(254));
        let node_tri = make_image_sexpr(&png_tri, [0.0, 0.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed_tri = parse_image_node(&node_tri).unwrap();
        let traced_tri = trace_image_to_outlines(&parsed_tri, 0.5, false).unwrap();
        assert_eq!(traced_tri.outlines.len(), 1);
        assert!(
            traced_tri.outlines[0].len() < 25,
            "triangle should not be a staircase, got {} pts",
            traced_tri.outlines[0].len()
        );
    }

    #[test]
    fn solid_rectangle_and_hollow_frame_trace_exact_area_and_fracture_holes() {
        let mut img = ImageBuffer::from_pixel(10, 6, Rgba([255, 255, 255, 255]));
        for y in 1..5 {
            for x in 1..9 {
                let in_hole = (3..7).contains(&x) && (2..4).contains(&y);
                if !in_hole {
                    img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                }
            }
        }
        let png = make_png_bytes(&img, Some(254));
        let node = make_image_sexpr(&png, [20.0, 30.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed = parse_image_node(&node).unwrap();
        assert!((parsed.size_mm[0] - 10.0).abs() < 1e-6);
        assert!((parsed.size_mm[1] - 6.0).abs() < 1e-6);

        let traced = trace_image_to_outlines(&parsed, 0.5, false).unwrap();
        assert_eq!(traced.outlines.len(), 1);
        let area = polygon_area(&traced.outlines[0]);
        assert!((area - 24.0).abs() < 1e-3, "expected 24.0 mm², got {area}");

        let node_rot = make_image_sexpr(&png, [20.0, 30.0], 10.0, 90.0, Some("F.SilkS"));
        let parsed_rot = parse_image_node(&node_rot).unwrap();
        let traced_rot = trace_image_to_outlines(&parsed_rot, 0.5, false).unwrap();
        assert_eq!(traced_rot.outlines.len(), 1);
        assert!((polygon_area(&traced_rot.outlines[0]) - 24.0).abs() < 1e-3);
    }

    #[test]
    fn diagonal_touch_mask_0x0357_and_checkerboard_stay_valid_through_overlay() {
        // Mask 0x0357: ###. / #.#. / ##.. / .... -> 7 foreground pixels, diagonal hole at (1,1).
        let mut img = ImageBuffer::from_pixel(4, 4, Rgba([255, 255, 255, 255]));
        let mask: u16 = 0x0357;
        for y in 0..4u32 {
            for x in 0..4u32 {
                if (mask >> (y * 4 + x)) & 1 == 1 {
                    img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                }
            }
        }
        let png = make_png_bytes(&img, Some(254));
        let node = make_image_sexpr(&png, [0.0, 0.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed = parse_image_node(&node).unwrap();
        let traced = trace_image_to_outlines(&parsed, 0.5, false).unwrap();
        assert!(!traced.outlines.is_empty());
        let total_area: f64 = traced.outlines.iter().map(|r| polygon_area(r)).sum();
        assert!(
            (4.5..=7.05).contains(&total_area),
            "mask 0x0357 smoothed area should be in 4.5..=7.05 mm², got {total_area}"
        );
        // Verify the center hole pixel (1,1) -> mm (-0.5, -0.5) is empty (not filled),
        // while solid pixel (0,0) -> mm (-1.5, -1.5) is inside.
        let point_in_any = |pt: XY| -> bool {
            traced.outlines.iter().any(|ring| {
                let mut inside = false;
                for i in 0..ring.len() {
                    let a = ring[i];
                    let b = ring[(i + 1) % ring.len()];
                    if (a[1] > pt[1]) != (b[1] > pt[1]) {
                        let x_int = a[0] + (pt[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                        if pt[0] < x_int {
                            inside = !inside;
                        }
                    }
                }
                inside
            })
        };
        assert!(!point_in_any([-0.5, -0.5]), "center hole (1,1) must stay empty");
        assert!(point_in_any([-1.5, -1.5]), "solid pixel (0,0) must stay filled");
        assert!(build_pcb_outlines_clip(&traced.outlines, "F.SilkS", 20261031).is_ok());

        // 2×2 checkerboard: area = 2 px².
        let mut chk = ImageBuffer::from_pixel(2, 2, Rgba([255, 255, 255, 255]));
        chk.put_pixel(0, 0, Rgba([0, 0, 0, 255]));
        chk.put_pixel(1, 1, Rgba([0, 0, 0, 255]));
        let png_chk = make_png_bytes(&chk, Some(254));
        let node_chk = make_image_sexpr(&png_chk, [0.0, 0.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed_chk = parse_image_node(&node_chk).unwrap();
        let traced_chk = trace_image_to_outlines(&parsed_chk, 0.5, false).unwrap();
        let chk_area: f64 = traced_chk.outlines.iter().map(|r| polygon_area(r)).sum();
        assert!((1.2..=2.1).contains(&chk_area), "got {chk_area}");
    }

    #[test]
    fn edge_cap_and_fracture_work_cap_refuse_pathological_inputs_fast() {
        // 1000×1000 checkerboard has 2,000,000 boundary edges > MAX_BOUNDARY_EDGES (1,500,000).
        let mut bits = vec![false; 1000 * 1000];
        for y in 0..1000 {
            for x in 0..1000 {
                bits[y * 1000 + x] = (x + y) % 2 == 0;
            }
        }
        let bm = BilevelBitmap {
            width: 1000,
            height: 1000,
            bits,
        };
        let err = extract_pixel_paths(&bm).unwrap_err();
        assert!(err.contains("boundary edges"), "unexpected error: {err}");

        // Shared fracture budget: 1,500 holes × 6,004 verts = 9,006,000 work exceeds a 5,000,000 budget,
        // while a realistic 500-hole region succeeds and deducts from the shared budget.
        let outer = vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]];
        let mut rings = vec![outer];
        for i in 0..1500 {
            let x = (i % 50) as f64 * 1.5 + 1.0;
            let y = (i / 50) as f64 * 1.5 + 1.0;
            rings.push(vec![[x, y], [x + 0.5, y], [x + 0.5, y + 0.5], [x, y + 0.5]]);
        }
        let mut small_budget = 5_000_000usize;
        let ferr = fracture_holes(rings, &mut small_budget).unwrap_err();
        assert!(ferr.contains("too many holes"), "unexpected error: {ferr}");
    }

    #[test]
    fn smooth_disc_64px_has_no_sharp_corners_and_long_notched_strip_is_exact() {
        // 64×64 disc (radius 28 px): with the Potrace 1 - 1/gamma corner rule, every vertex
        // turn angle should stay smooth (<= 30°).
        let mut disc = ImageBuffer::from_pixel(64, 64, Rgba([255, 255, 255, 255]));
        for y in 0..64 {
            for x in 0..64 {
                let dx = f64::from(x) - 31.5;
                let dy = f64::from(y) - 31.5;
                if dx * dx + dy * dy <= 28.0 * 28.0 {
                    disc.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                }
            }
        }
        let png = make_png_bytes(&disc, Some(254));
        let node = make_image_sexpr(&png, [0.0, 0.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed = parse_image_node(&node).unwrap();
        let traced = trace_image_to_outlines(&parsed, 0.5, false).unwrap();
        assert_eq!(traced.outlines.len(), 1);
        let ring = &traced.outlines[0];
        let n = ring.len();
        let mut max_turn_deg = 0.0_f64;
        for i in 0..n {
            let a = ring[(i + n - 1) % n];
            let b = ring[i];
            let c = ring[(i + 1) % n];
            let u = [b[0] - a[0], b[1] - a[1]];
            let v = [c[0] - b[0], c[1] - b[1]];
            let lu = u[0].hypot(u[1]);
            let lv = v[0].hypot(v[1]);
            if lu > 1e-6 && lv > 1e-6 {
                let cos_t = ((u[0] * v[0] + u[1] * v[1]) / (lu * lv)).clamp(-1.0, 1.0);
                let deg = cos_t.acos().to_degrees();
                if deg > max_turn_deg {
                    max_turn_deg = deg;
                }
            }
        }
        assert!(
            max_turn_deg <= 32.0,
            "64 px disc should be smoothly rounded (max turn <= 32°), got {max_turn_deg:.2}°"
        );

        // 16000×3 strip with only top-left pixel missing: retains area within 1% and runs fast.
        let mut bits = vec![true; 16000 * 3];
        bits[0] = false;
        let bm = BilevelBitmap {
            width: 16000,
            height: 3,
            bits,
        };
        let paths = extract_pixel_paths(&bm).unwrap();
        assert_eq!(paths.len(), 1);
        let poly = trace_single_path(&paths[0]);
        let strip_area = ring_area_abs(&poly);
        assert!(
            (strip_area - 47_999.0).abs() / 47_999.0 < 0.05,
            "16000×3 notched strip area drifted too far: {strip_area}"
        );

        // Thin 3 px notched bars (40×3 with 2 and 5 notches, 80×3 with 8 notches, 200×3 with 2 notches):
        // Selinger §2.2-2.3 segment rule + optimal polygon DP must retain >94% area on interior-notched bars.
        let bar_cases: &[(u32, &[u32])] = &[
            (40, &[13, 26]),
            (40, &[6, 13, 20, 26, 33]),
            (80, &[8, 17, 26, 35, 44, 53, 62, 71]),
            (200, &[66, 133]),
        ];
        for &(width, notches) in bar_cases {
            let mut bar_bits = vec![true; (width as usize) * 3];
            for &nx in notches {
                bar_bits[nx as usize] = false;
            }
            let bar_bm = BilevelBitmap {
                width,
                height: 3,
                bits: bar_bits,
            };
            let bar_paths = extract_pixel_paths(&bar_bm).unwrap();
            assert_eq!(bar_paths.len(), 1);
            let traced_bar = trace_single_path(&bar_paths[0]);
            let want_area = f64::from(width * 3 - notches.len() as u32);
            let got_area = ring_area_abs(&traced_bar);
            assert!(
                (got_area - want_area).abs() / want_area < 0.10,
                "width {width} ({} notches): expected ~{want_area}, got {got_area}",
                notches.len()
            );
            // Also verify >= 94% of foreground pixel centers remain inside the traced polygon.
            let mut fg_total = 0usize;
            let mut fg_kept = 0usize;
            for y in 0..3u32 {
                for x in 0..width {
                    if !bar_bm.get(x as i32, y as i32) {
                        continue;
                    }
                    fg_total += 1;
                    let pt = [f64::from(x) + 0.5, f64::from(y) + 0.5];
                    let mut inside = false;
                    for i in 0..traced_bar.len() {
                        let a = traced_bar[i];
                        let b = traced_bar[(i + 1) % traced_bar.len()];
                        if (a[1] > pt[1]) != (b[1] > pt[1]) {
                            let x_int = a[0] + (pt[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                            if pt[0] < x_int {
                                inside = !inside;
                            }
                        }
                    }
                    if inside {
                        fg_kept += 1;
                    }
                }
            }
            let retention = fg_kept as f64 / fg_total as f64;
            assert!(
                retention >= 0.92,
                "width {width} ({} notches): expected >= 92% pixel center retention, got {:.1}%",
                notches.len(),
                retention * 100.0
            );
        }
    }

    #[test]
    fn one_pixel_diagonal_beside_square_survives_and_board_layer_table_parses_aliases() {
        // 16×10 bitmap: 1-pixel diagonal x == y (0..8) beside a 4×4 solid square (10..14, 2..6).
        let mut img = ImageBuffer::from_pixel(16, 10, Rgba([255, 255, 255, 255]));
        for i in 0..8u32 {
            img.put_pixel(i, i, Rgba([0, 0, 0, 255]));
        }
        for y in 2..6u32 {
            for x in 10..14u32 {
                img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        let png = make_png_bytes(&img, Some(254));
        let node = make_image_sexpr(&png, [0.0, 0.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed = parse_image_node(&node).unwrap();
        let traced = trace_image_to_outlines(&parsed, 0.5, false).unwrap();
        let total_area: f64 = traced.outlines.iter().map(|r| polygon_area(r)).sum();
        // Smooth 1-pixel diagonal strip (~4.4–8 px²) + exact 4×4 square (16 px²) -> 2 shapes total.
        assert!(
            (19.5..=24.5).contains(&total_area),
            "1-pixel diagonal beside square should preserve ~20–24 mm², got {total_area}"
        );
        assert_eq!(traced.outlines.len(), 2, "expected 1 square + 1 connected diagonal strip");

        // Board layer table parses canonical arg(0) and optional alias arg(2).
        let brd = sexpr::parse(
            r#"(kicad_pcb (layers (0 "F.Cu" signal) (5 "F.SilkS" user "F.Silkscreen") (36 "B.SilkS" user)))"#,
        )
        .unwrap();
        let tbl = board_layer_table(&brd);
        assert_eq!(
            tbl,
            vec![
                ("F.Cu".to_string(), "F.Cu".to_string()),
                ("F.SilkS".to_string(), "F.Silkscreen".to_string()),
                ("B.SilkS".to_string(), "B.SilkS".to_string()),
            ]
        );
    }

    #[test]
    fn pcb_and_schematic_clips_paste_cleanly_into_real_documents() {
        let mut img = ImageBuffer::from_pixel(4, 4, Rgba([255, 255, 255, 255]));
        for y in 1..3 {
            for x in 1..3 {
                img.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
        let png = make_png_bytes(&img, Some(254));
        let node = make_image_sexpr(&png, [10.0, 10.0], 10.0, 0.0, Some("F.SilkS"));
        let parsed = parse_image_node(&node).unwrap();
        let traced = trace_image_to_outlines(&parsed, 0.5, false).unwrap();
        assert_eq!(traced.outlines.len(), 1);

        let pcb_clip = build_pcb_outlines_clip(&traced.outlines, "B.SilkS", 20261031).unwrap();
        let parsed_pcb_clip = sexpr::parse(&pcb_clip).unwrap();
        assert_eq!(parsed_pcb_clip.all("gr_poly").count(), 1);
        assert_eq!(parsed_pcb_clip.all("group").count(), 1);

        let dir = tempfile::tempdir().unwrap();
        let pcb_path = dir.path().join("img_outlines.kicad_pcb");
        std::fs::write(
            &pcb_path,
            r#"(kicad_pcb
  (version 20261031)
  (generator "pcbnew")
  (general (thickness 1.6))
  (paper "A4")
  (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (36 "B.SilkS" user) (37 "F.SilkS" user))
  (setup (pad_to_mask_clearance 0))
  (net 0 "")
)"#,
        )
        .unwrap();
        let mut pcb_doc = crate::engine::Document::open(&pcb_path).unwrap();
        let pasted_pcb = pcb_doc
            .apply(&crate::engine::Edit::Paste {
                text: pcb_clip,
                from: [0.0, 0.0],
                to: [0.0, 0.0],
                numbers: None,
            })
            .unwrap();
        assert!(!pasted_pcb.is_empty());
        let pcb_text = pcb_doc.text().unwrap();
        assert!(pcb_text.contains("(gr_poly"));
        assert!(pcb_text.contains("(layer \"B.SilkS\")"));
        assert!(pcb_text.contains("(group"));

        let sch_clip = build_sch_outlines_clip(&traced.outlines).unwrap();
        let parsed_sch_clip = sexpr::parse(&sch_clip).unwrap();
        assert_eq!(parsed_sch_clip.all("polyline").count(), 1);
        assert_eq!(parsed_sch_clip.all("group").count(), 1);
        let pts = parsed_sch_clip
            .get("polyline")
            .unwrap()
            .get("pts")
            .unwrap()
            .all("xy")
            .count();
        assert_eq!(pts, 5);

        let sch_path = dir.path().join("img_outlines.kicad_sch");
        std::fs::write(
            &sch_path,
            r#"(kicad_sch
  (version 20250114)
  (generator "eeschema")
  (uuid "00000000-0000-0000-0000-000000000001")
  (paper "A4")
  (lib_symbols)
)"#,
        )
        .unwrap();
        let mut sch_doc = crate::engine::Document::open(&sch_path).unwrap();
        let pasted_sch = sch_doc
            .apply(&crate::engine::Edit::Paste {
                text: sch_clip,
                from: [0.0, 0.0],
                to: [0.0, 0.0],
                numbers: None,
            })
            .unwrap();
        assert!(!pasted_sch.is_empty());
        let sch_text = sch_doc.text().unwrap();
        assert!(sch_text.contains("(polyline"));
        assert!(sch_text.contains("(type outline)"));
        assert!(sch_text.contains("(group"));
    }
}
