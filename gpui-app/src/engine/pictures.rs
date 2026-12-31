//! The pictures on a board or a sheet, of which the engine only knows that they are there.
use super::*;
use crate::canvas::pictures::{self, FRAME, Picture, Print, decode_with};
use crate::editors::sexpr::{atom, list, num, quote};
use crate::editors::tools::Mirror;
use crate::editors::sexpr::Sexpr;
use base64::Engine;
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

/// The pictures of a document, kept so that an edit elsewhere does not read them again.
#[derive(Clone, Default)]
pub(super) struct Pictures {
    /// By everything the document says of one. `None` cannot be read, and so is not shown.
    known: HashMap<u64, Option<Placed>>,
    /// Those there now, in the order they are drawn.
    now: Vec<(u32, Placed)>,
}
#[derive(Clone)]
struct Placed {
    /// What its pixels were made of, which moving and scaling do not change.
    of: u64,
    center: XY,
    angle: f64,
    print: Arc<Print>,
}
/// The largest side of what is kept of one, in pixels.
const MOST: u32 = 2048;

fn mark(what: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    what.hash(&mut h);
    h.finish()
}

impl Placed {
    fn read(n: &Sexpr, known: &HashMap<u64, Option<Placed>>, shade: f64, legacy_dpi: bool) -> Option<Self> {
        let of = |key: &str| n.get(key).and_then(|v| v.num(0)).filter(|v| v.is_finite());
        let center = [n.get("at")?.num(0)?, n.get("at")?.num(1)?];
        let scale = of("scale").filter(|s| *s > 0. && *s <= 1e4).unwrap_or(1.);
        let angle = of("rotate").unwrap_or(0.);
        let opacity = shade * of("opacity").unwrap_or(1.).clamp(0., 1.);
        let data: String = n.get("data")?.items().iter().skip(1).map(Sexpr::text).collect();
        let key = mark((&data, [angle, opacity].map(f64::to_bits), legacy_dpi));
        let same = known.values().flatten().find(|p| p.of == key).map(|p| p.print.clone());
        let print = match same {
            Some(print) => Arc::new(print.scaled(scale, angle)),
            None => {
                let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
                Arc::new(Print::new(decode_with(&bytes, MOST, legacy_dpi)?, scale, angle, opacity))
            }
        };
        Some(Self { of: key, center, angle, print })
    }
    /// A point as seen from the middle of the picture, along its own sides.
    fn inside(&self, at: XY) -> XY {
        let (s, c) = self.angle.to_radians().sin_cos();
        let [x, y] = [at[0] - self.center[0], at[1] - self.center[1]];
        [x * c - y * s, x * s + y * c]
    }
    fn corners(&self) -> [XY; 4] {
        let (s, c) = self.angle.to_radians().sin_cos();
        [[-1., -1.], [1., -1.], [1., 1.], [-1., 1.]].map(|[x, y]| {
            let [x, y] = [x * self.print.mm[0] / 2., y * self.print.mm[1] / 2.];
            [self.center[0] + x * c + y * s, self.center[1] - x * s + y * c]
        })
    }
}

/// KiCad shows a footprint's tracing pictures only in its own editor. The
/// transparent frame contributes to Fit but cannot intercept clicks on pads.
#[derive(Default)]
pub(crate) struct LibraryPictures(HashMap<u64, Option<Placed>>);

impl LibraryPictures {
    pub(crate) fn read(&mut self, cell: Option<&Sexpr>, items: &mut Vec<Item>) -> Vec<Picture> {
        let previous = std::mem::take(&mut self.0);
        let Some(fp) = cell.filter(|n| matches!(n.key(), "footprint" | "module")) else {
            return vec![];
        };
        let legacy_dpi = {
            let v = footprint_format::version_of(fp);
            v > 0 && v < footprint_format::PICTURE_DPI_SINCE
        };
        let mut prints = vec![];
        for image in fp.all("image") {
            let key = mark((image.compact(), legacy_dpi));
            let placed = self.0.entry(key).or_insert_with(|| {
                previous.get(&key).cloned().unwrap_or_else(|| Placed::read(image, &previous, 0.6, legacy_dpi))
            });
            let Some(p) = placed else { continue };
            let corners = p.corners();
            items.extend((0..4).map(|k| Item {
                id: 0,
                layer: 0,
                color: FRAME,
                shape: Shape::Line(corners[k], corners[(k + 1) % 4], 0.),
            }));
            prints.push(Picture { layer: 0, center: p.center, print: p.print.clone() });
        }
        prints
    }
}

impl Doc {
    /// Boards older than `20260623` use KiCad 10.0's truncated integer PNG `pHYs` DPI.
    pub(super) fn is_legacy_picture_dpi(&self) -> bool {
        self.kind == KB_DOC_BOARD
            && self
                .file_version()
                .is_ok_and(|v| v < footprint_format::PICTURE_DPI_SINCE)
    }

    /// Those now in the document. Each also gets a frame, which is what a marquee and Zoom to Fit
    /// go by and what shows that it is selected.
    pub(super) fn read_pictures(&mut self) -> (Vec<Picture>, Vec<(Item, u32)>) {
        let was = std::mem::take(&mut self.pictures);
        let mut next = Pictures::default();
        let (mut all, mut frames) = (vec![], vec![]);
        // KiCad shows them at 60 % on a board, so that copper stands out.
        let shade = if self.kind == KB_DOC_BOARD { 0.6 } else { 1. };
        let legacy_dpi = self.is_legacy_picture_dpi();
        // Footprint tracing images have scene owners but are visible only in
        // the footprint editor. Do not add hit targets or Fit bounds here.
        for (i, t) in self.items.iter().enumerate().filter(|(_, t)| t.kind == KB_ITEM_IMAGE && t.parent == KB_NONE) {
            let Ok(source) = self.source(*t) else { continue };
            let key = mark((&source, legacy_dpi));
            let placed = match was.known.get(&key) {
                Some(p) => p.clone(),
                None => sexpr::parse(&source).ok().and_then(|n| Placed::read(&n, &was.known, shade, legacy_dpi)),
            };
            next.known.insert(key, placed.clone());
            let Some(p) = placed else { continue };
            let corners = p.corners();
            frames.extend((0..4).map(|k| {
                let shape = Shape::Line(corners[k], corners[(k + 1) % 4], 0.);
                (Item { id: self.ids[i], layer: t.layer, color: FRAME, shape }, i as u32)
            }));
            all.push(Picture { layer: t.layer, center: p.center, print: p.print.clone() });
            next.now.push((i as u32, p));
        }
        self.pictures = next;
        (all, frames)
    }
    /// The pictures at a point, the one on top first.
    pub(super) fn pictures_at(&self, at: XY, t: f64) -> impl Iterator<Item = u32> + '_ {
        let on = move |p: &Placed| {
            let [x, y] = p.inside(at);
            x.abs() <= p.print.mm[0] / 2. + t && y.abs() <= p.print.mm[1] / 2. + t
        };
        self.pictures.now.iter().rev().filter(move |(_, p)| on(p)).map(|p| p.0)
    }
}

/// The bytes of the file inside.
pub(super) fn file(n: &Sexpr) -> Option<Vec<u8>> {
    let data: String = n.get("data")?.items().iter().skip(1).map(Sexpr::text).collect();
    base64::engine::general_purpose::STANDARD.decode(data).ok()
}
/// In the pieces KiCad writes.
fn data(bytes: &[u8]) -> Sexpr {
    let text = base64::engine::general_purpose::STANDARD.encode(bytes);
    list("data", text.as_bytes().chunks(76).map(|c| quote(std::str::from_utf8(c).unwrap_or_default())))
}
/// A setting where KiCad writes it, or nowhere when it is what KiCad takes anyway.
fn put(n: &mut Sexpr, key: &str, value: f64, usual: f64) {
    n.items_mut().retain(|c| c.key() != key);
    if value == usual {
        return;
    }
    const ORDER: [&str; 6] = ["image", "at", "layer", "rotate", "scale", "opacity"];
    let before = &ORDER[..ORDER.iter().position(|k| *k == key).unwrap_or(ORDER.len())];
    let at = n.items().iter().rposition(|c| before.contains(&c.key())).map_or(1, |i| i + 1).max(1);
    n.items_mut().insert(at, list(key, [num(value)]));
}
fn setting(n: &Sexpr, key: &str, usual: f64) -> f64 {
    n.get(key).and_then(|v| v.num(0)).unwrap_or(usual)
}
/// Within one turn, as KiCad keeps it for pictures.
fn whole_turn(angle: f64) -> f64 {
    ((angle * 1e6).round() / 1e6).rem_euclid(360.)
}
pub(super) fn is(n: &Sexpr) -> bool {
    n.key() == "image"
}
pub(super) fn box_of_for(n: &Sexpr, legacy_dpi: bool) -> Option<crate::editors::corners::PictureBox> {
    if !is(n) {
        return None;
    }
    let center = n.xy("at")?;
    let base_mm = file(n).and_then(|f| pictures::size_with(&f, legacy_dpi))?;
    let scale = setting(n, "scale", 1.);
    let angle = setting(n, "rotate", 0.);
    Some(crate::editors::corners::PictureBox { center, base_mm, scale, angle })
}
pub(super) fn box_of(n: &Sexpr) -> Option<crate::editors::corners::PictureBox> {
    box_of_for(n, false)
}
pub(super) fn write_box(n: &mut Sexpr, p: &crate::editors::corners::PictureBox) {
    n.set(list("at", p.center.map(num)));
    put(n, "scale", p.scale, 1.);
}
pub(super) fn properties_for(n: &Sexpr, legacy_dpi: bool) -> Vec<(String, String)> {
    if !is(n) {
        return vec![];
    }
    let scale = setting(n, "scale", 1.);
    let mut out = vec![("Scale", scale)];
    if let Some(mm) = file(n).and_then(|f| pictures::size_with(&f, legacy_dpi)) {
        out.extend([("Width", mm[0] * scale), ("Height", mm[1] * scale)]);
    }
    out.extend([("Angle", setting(n, "rotate", 0.)), ("Opacity", setting(n, "opacity", 1.))]);
    // As many places as KiCad shows. The file keeps what was typed.
    out.into_iter().map(|(k, v)| (k.into(), num((v * 1e4).round() / 1e4).text())).collect()
}
pub(super) fn properties(n: &Sexpr) -> Vec<(String, String)> {
    properties_for(n, false)
}
/// Board format version that introduced `(image ... (rotate ...))` and `(opacity ...)`.
pub(super) const PICTURE_TRANSFORM_SINCE: i64 = 20261025;

/// Whether that is a setting of a picture. Its width and height go together.
pub(super) fn set_for(n: &mut Sexpr, key: &str, value: &str, board_version: Option<i64>) -> R<bool> {
    if !is(n) || !matches!(key, "Scale" | "Width" | "Height" | "Angle" | "Opacity") {
        return Ok(false);
    }
    let legacy_dpi = board_version.is_some_and(|v| v < footprint_format::PICTURE_DPI_SINCE);
    let allow_transform = board_version.is_none_or(|v| v >= PICTURE_TRANSFORM_SINCE);
    let plain = || value.trim().trim_end_matches('°').parse::<f64>().ok().filter(|v| v.is_finite()).ok_or(format!("{value} is not a number"));
    match key {
        "Angle" => {
            let angle = whole_turn(plain()?);
            if !allow_transform && angle != 0. {
                return Err("Rotating a picture requires board format 20261025 or newer; setting 0° is allowed.".into());
            }
            put(n, "rotate", angle, 0.);
        }
        "Opacity" => {
            let v = plain()?;
            if !(0. ..=1.).contains(&v) {
                return Err("The opacity is between 0 and 1".into());
            }
            if !allow_transform && v != 1. {
                return Err("Picture opacity requires board format 20261025 or newer; setting 1 is allowed.".into());
            }
            put(n, "opacity", v, 1.);
        }
        _ => {
            let mm = file(n).and_then(|f| pictures::size_with(&f, legacy_dpi)).ok_or("This picture cannot be read")?;
            let scale = match key {
                "Scale" => plain()?,
                "Width" => board_edits::length(value)? / mm[0],
                _ => board_edits::length(value)? / mm[1],
            };
            if scale <= 0. || mm.iter().any(|d| d * scale > 2000. || d * scale < 1e-3) {
                return Err("The picture would be too large or too small".into());
            }
            put(n, "scale", scale, 1.);
        }
    }
    Ok(true)
}
pub(super) fn set(n: &mut Sexpr, key: &str, value: &str) -> R<bool> {
    set_for(n, key, value, None)
}
/// Bake `ccw_quarters` quarter-turns into `n`'s embedded raster pixels, preserving raw PNG
/// `pHYs` order and compensating legacy JPEG→PNG scale if `legacy_dpi` is true.
fn bake_quarter_turn(n: &mut Sexpr, ccw_quarters: u8, legacy_dpi: bool) -> R<()> {
    let q = ccw_quarters % 4;
    if q == 0 {
        return Ok(());
    }
    let orig = file(n).ok_or("This picture cannot be read")?;
    let turned_bytes =
        pictures::rotated_quarter(&orig, q).ok_or("This picture cannot be read")?;
    if legacy_dpi {
        let old_pitch = pictures::pitch_with(&orig, true);
        let new_pitch = pictures::pitch_with(&turned_bytes, true);
        if old_pitch > 0. && new_pitch > 0. && (old_pitch - new_pitch).abs() > 1e-12 {
            let scale = setting(n, "scale", 1.);
            put(n, "scale", scale * old_pitch / new_pitch, 1.);
        }
    }
    *n.get_mut("data").ok_or("This picture cannot be read")? = data(&turned_bytes);
    Ok(())
}

/// Turned about a point, by any angle. On boards older than `20261025`, quarter-turns (90°/180°/270°)
/// are baked into the raster pixels (matching KiCad 10.0 `BITMAP_BASE::Rotate`) without writing `(rotate ...)`,
/// and non-cardinal angles are refused.
pub(super) fn turn_for(n: &mut Sexpr, about: XY, degrees: f64, board_version: Option<i64>) -> R<()> {
    let cur = setting(n, "rotate", 0.);
    let angle = whole_turn(cur + degrees);
    let at = n.xy("at").ok_or("The picture has no place")?;
    let ((s, c), [x, y]) = (degrees.to_radians().sin_cos(), [at[0] - about[0], at[1] - about[1]]);
    let [x, y] = [about[0] + x * c + y * s, about[1] - x * s + y * c];
    units(x)?;
    units(y)?;
    if board_version.is_some_and(|v| v < PICTURE_TRANSFORM_SINCE) && angle != 0. {
        let quarters_f = angle / 90.;
        let quarters_r = quarters_f.round();
        if (quarters_f - quarters_r).abs() > 1e-6 {
            return Err("Rotating a picture by a non-90° angle requires board format 20261025 or newer.".into());
        }
        let ccw_quarters = (quarters_r as i64).rem_euclid(4) as u8;
        let legacy_dpi = board_version.is_some_and(|v| v < footprint_format::PICTURE_DPI_SINCE);
        bake_quarter_turn(n, ccw_quarters, legacy_dpi)?;
        n.set(list("at", [num(x), num(y)]));
        put(n, "rotate", 0., 0.);
        return Ok(());
    }
    n.set(list("at", [num(x), num(y)]));
    put(n, "rotate", angle, 0.);
    Ok(())
}
/// Turned inside a footprint about `about` by `degrees`. On boards older than `20261025`,
/// moves the centre by the exact `degrees` and bakes the nearest quarter-turn into the pixels
/// using KiCad 10.0.6's exact tie rule (`common/reference_image.cpp`: thresholds 45, 135, 225, 315
/// strictly below `delta.rem_euclid(360.)`), never writing `(rotate ...)`.
pub(super) fn turn_in_footprint_for(
    n: &mut Sexpr,
    about: XY,
    degrees: f64,
    board_version: Option<i64>,
) -> R<()> {
    if !board_version.is_some_and(|v| v < PICTURE_TRANSFORM_SINCE) {
        return turn_for(n, about, degrees, board_version);
    }
    let at = n.xy("at").ok_or("The picture has no place")?;
    let ((s, c), [x, y]) = (degrees.to_radians().sin_cos(), [at[0] - about[0], at[1] - about[1]]);
    let [x, y] = [about[0] + x * c + y * s, about[1] - x * s + y * c];
    units(x)?;
    units(y)?;
    let delta = (setting(n, "rotate", 0.) + degrees).rem_euclid(360.);
    let ccw_quarters = ([45., 135., 225., 315.]
        .into_iter()
        .filter(|&t| delta > t)
        .count()
        % 4) as u8;
    let legacy_dpi = board_version.is_some_and(|v| v < footprint_format::PICTURE_DPI_SINCE);
    bake_quarter_turn(n, ccw_quarters, legacy_dpi)?;
    n.set(list("at", [num(x), num(y)]));
    put(n, "rotate", 0., 0.);
    Ok(())
}
pub(super) fn turn(n: &mut Sexpr, about: XY, degrees: f64) -> R<()> {
    turn_for(n, about, degrees, None)
}
/// The picture itself mirrored where it is. A reflection turns the other way round.
pub(super) fn mirror_for(n: &mut Sexpr, how: Mirror, legacy_dpi: bool) -> R<()> {
    let orig = file(n).ok_or("This picture cannot be read")?;
    let bytes = pictures::mirrored(&orig, how == Mirror::Horizontal)
        .ok_or("This picture cannot be read")?;
    if legacy_dpi
        && let (Some(old_mm), Some(new_mm)) =
            (pictures::size_with(&orig, true), pictures::size_with(&bytes, true))
        && old_mm[0] > 0.
        && new_mm[0] > 0.
        && (old_mm[0] - new_mm[0]).abs() > 1e-9
    {
        let scale = setting(n, "scale", 1.);
        put(n, "scale", scale * old_mm[0] / new_mm[0], 1.);
    }
    *n.get_mut("data").ok_or("This picture cannot be read")? = data(&bytes);
    let angle = whole_turn(-setting(n, "rotate", 0.));
    put(n, "rotate", angle, 0.);
    Ok(())
}
pub(super) fn mirror_for_board(n: &mut Sexpr, how: Mirror, board_version: Option<i64>) -> R<()> {
    let legacy_dpi = board_version.is_some_and(|v| v < footprint_format::PICTURE_DPI_SINCE);
    mirror_for(n, how, legacy_dpi)?;
    if board_version.is_some_and(|v| v < PICTURE_TRANSFORM_SINCE) {
        let angle = setting(n, "rotate", 0.);
        if angle != 0. {
            let quarters_f = angle / 90.;
            let quarters_r = quarters_f.round();
            if (quarters_f - quarters_r).abs() > 1e-6 {
                return Err("Mirroring a rotated picture requires board format 20261025 or newer.".into());
            }
            let ccw_quarters = (quarters_r as i64).rem_euclid(4) as u8;
            bake_quarter_turn(n, ccw_quarters, legacy_dpi)?;
            put(n, "rotate", 0., 0.);
        }
    }
    Ok(())
}
pub(super) fn mirror(n: &mut Sexpr, how: Mirror) -> R<()> {
    mirror_for(n, how, false)
}
/// The same about a line at this angle, once its centre has been moved.
pub(super) fn mirror_about_for(n: &mut Sexpr, axis: f64, board_version: Option<i64>) -> R<()> {
    let legacy_dpi = board_version.is_some_and(|v| v < footprint_format::PICTURE_DPI_SINCE);
    let allow_transform = board_version.is_none_or(|v| v >= PICTURE_TRANSFORM_SINCE);
    if !allow_transform {
        let twice = (2. * axis).rem_euclid(360.);
        if (twice - 180.).abs() < 1e-6 {
            return mirror_for_board(n, Mirror::Horizontal, board_version);
        }
        if twice < 1e-6 || (360. - twice) < 1e-6 {
            return mirror_for_board(n, Mirror::Vertical, board_version);
        }
        return Err("Mirroring a picture at an angle requires board format 20261025 or newer.".into());
    }
    mirror_for(n, Mirror::Vertical, legacy_dpi)?;
    let angle = whole_turn(setting(n, "rotate", 0.) + 2. * axis);
    put(n, "rotate", angle, 0.);
    Ok(())
}
#[allow(dead_code)]
pub(super) fn mirror_about(n: &mut Sexpr, axis: f64) -> R<()> {
    mirror_about_for(n, axis, None)
}
/// The footprint already moved the centre and swapped the layer. Keep KiCad's
/// pixel order and stored angle, even for a footprint that was already turned.
pub(super) fn flip_in_footprint_for(n: &mut Sexpr, board_version: Option<i64>) -> R<()> {
    mirror_about_for(n, 90., board_version)
}
#[allow(dead_code)]
pub(super) fn flip_in_footprint(n: &mut Sexpr) -> R<()> {
    flip_in_footprint_for(n, None)
}
/// A clipboard with a picture from a file, for a board's `(layers, layer, board_version)` or for a sheet.
pub fn clipping(bytes: &[u8], board: Option<(&Sexpr, &str, i64)>) -> R<String> {
    let bytes = pictures::fileable(bytes).ok_or("This is not a picture that can be read")?;
    let at = list("at", [num(0.), num(0.)]);
    Ok(match board {
        Some((layers, layer, board_version)) => {
            let ver = if board_version > 0 { board_version } else { 20261031 };
            let mut img = list("image", [at, list("layer", [quote(layer)]), data(&bytes), board_edits::fresh()]);
            if ver < footprint_format::PICTURE_DPI_SINCE {
                footprint_format::pictures(&mut img, true);
            }
            list("kicad_pcb", [
                list("version", [atom(&ver.to_string())]),
                list("generator", [quote("kicad-blood")]),
                layers.clone(),
                img,
            ]).to_file()
        }
        None => list("image", [at, board_edits::fresh(), data(&bytes)]).to_file(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_picture_that_only_moved_is_not_read_again() {
        let mut png = vec![];
        let pixels = image::RgbaImage::from_pixel(30, 10, image::Rgba([1, 2, 3, 255]));
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let data = base64::engine::general_purpose::STANDARD.encode(png);
        let read = |x: f64, angle: f64, known: &_| {
            let n = format!("(image (at {x} 5) (layer \"F.SilkS\") (rotate {angle}) (scale 2) (data \"{data}\"))");
            Placed::read(&sexpr::parse(&n).unwrap(), known, 1., false).unwrap()
        };
        let first = read(10., 90., &HashMap::new());
        let known = HashMap::from([(0, Some(first.clone()))]);
        assert_eq!((read(40., 90., &known).of, read(40., 90., &known).print.mm), (first.of, first.print.mm));
        assert_ne!(read(10., 0., &known).of, first.of);
        // 30 by 10 pixels at 300 to the inch, twice as large and standing.
        let long = 30. * 25.4 / 300.;
        assert!(first.inside([10., 5. - long + 0.01])[0].abs() < first.print.mm[0] / 2.);
        assert!(first.inside([10. + long / 2., 5.])[1].abs() > first.print.mm[1] / 2.);
        assert!(first.corners().iter().all(|c| ((c[1] - 5.).abs() - long).abs() < 1e-9));
    }
    #[test]
    #[ignore = "requires the Blood shared library with footprint image transforms"]
    fn footprint_image_owner_moves_without_painting_on_board() {
        library().unwrap();
        // A board of an older format has no angle for it: the picture itself is turned instead.
        for (version, angle) in [(20260306, 0.), (PICTURE_TRANSFORM_SINCE, 180.)] {
        let mut png = vec![];
        image::RgbaImage::from_fn(30, 10, |x, y| image::Rgba([x as u8 * 8, y as u8 * 20, 0, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let payload = data(&png).compact();
        let board = format!(r#"(kicad_pcb (version {version}) (generator "test")
            (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (37 "F.SilkS" user))
            (footprint "Trace" (layer "F.Cu") (uuid "11111111-1111-4111-8111-111111111111")
                (at 10 20)
                (image (at 13 24) (layer "F.SilkS") (rotate 90) {payload}
                    (uuid "22222222-2222-4222-8222-222222222222")))
            (image (at 5 6) (layer "F.SilkS") {payload}
                (uuid "33333333-3333-4333-8333-333333333333")))"#);
        let mut doc = Doc::default();
        status("open", unsafe { api().kb_doc_open_bytes(board.as_ptr(), board.len(), &mut doc.h) }).unwrap();
        doc.refresh().unwrap();
        let id = doc.ids[doc.items.iter().position(|t| t.kind == KB_ITEM_FOOTPRINT).unwrap()];
        let original = doc.source(doc.get(id).unwrap()).unwrap();
        assert_eq!(doc.items.iter().filter(|t| t.kind == KB_ITEM_IMAGE).count(), 2);
        let scene = doc.scene().unwrap();
        assert_eq!(scene.pictures.len(), 1);
        assert_eq!(scene.pictures[0].center, [5., 6.]);
        assert_eq!(doc.pictures_at([13., 24.], 0.).count(), 0);
        doc.apply("", &Edit::Move { ids: vec![id], delta: [2., -1.] }).unwrap();
        doc.apply("", &Edit::Rotate { ids: vec![id], center: [12., 19.], degrees: 90. }).unwrap();
        let fp = doc.expression(doc.get(id).unwrap()).unwrap();
        let pic = fp.get("image").unwrap();
        assert_eq!(pic.xy("at"), Some([16., 16.]));
        assert_eq!(setting(pic, "rotate", 0.), angle);
        let was = sexpr::parse(&original).unwrap();
        assert_eq!(pic.get("data") == was.get("image").unwrap().get("data"), angle != 0.);
        doc.undo("").unwrap();
        doc.undo("").unwrap();
        assert_eq!(doc.source(doc.get(id).unwrap()).unwrap(), original);
        }
    }

    #[test]
    fn tracing_picture_is_only_in_the_footprint_editor() {
        let mut png = vec![];
        image::RgbaImage::from_fn(30, 10, |x, y| image::Rgba([x as u8 * 8, y as u8 * 20, 0, 255])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut fp = sexpr::parse("(footprint A (image (at 2 3) (rotate 90) (scale 2)))").unwrap();
        fp.get_mut("image").unwrap().set(data(&png));
        let mut cache = LibraryPictures::default();
        let mut frames = vec![];
        let first = cache.read(Some(&fp), &mut frames);
        assert_eq!(first[0].center, [2., 3.]);
        assert_eq!(frames.len(), 4);
        assert!(frames.iter().all(|i| i.id == 0));
        let bounds = crate::canvas::Scene::new(frames).bounds();
        assert!((bounds[3] - bounds[1] - 5.08).abs() < 1e-6);
        let next = cache.read(Some(&fp), &mut vec![]);
        assert!(Arc::ptr_eq(&first[0].print, &next[0].print));
        let board = list("kicad_pcb", [fp]);
        let mut frames = vec![];
        assert!(cache.read(Some(&board), &mut frames).is_empty());
        assert!(frames.is_empty() && cache.0.is_empty());
    }

    #[test]
    fn footprint_picture_uses_board_coordinates() {
        let mut png = vec![];
        let mut pixels = image::RgbaImage::new(3, 2);
        pixels.put_pixel(0, 0, image::Rgba([200, 0, 0, 255]));
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let mut fp = sexpr::parse(r#"(footprint "Test" (layer "F.Cu")
            (transform (translate 20 30) (rotate 30))
            (image (at 25 33) (layer "F.SilkS") (rotate 15) (scale 2) (opacity 0.4)))"#).unwrap();
        fp.get_mut("image").unwrap().set(data(&png));
        board_edits::shift(&mut fp, [2., 1.]);
        board_edits::flip_footprint(&mut fp, 18., 2).unwrap();
        let pic = fp.get("image").unwrap();
        assert_eq!(pic.xy("at"), Some([9., 34.]));
        assert_eq!(pic.get("layer").unwrap().arg(0), "B.SilkS");
        assert_eq!(setting(pic, "rotate", 0.), 165.);
        let raster = |n: &Sexpr| image::load_from_memory(&file(n).unwrap()).unwrap().into_rgba8();
        assert_eq!(raster(pic), image::imageops::flip_vertical(&pixels));
        board_edits::flip_footprint(&mut fp, 18., 2).unwrap();
        let pic = fp.get("image").unwrap();
        assert_eq!(pic.xy("at"), Some([27., 34.]));
        assert_eq!(pic.get("layer").unwrap().arg(0), "F.SilkS");
        assert_eq!(setting(pic, "rotate", 0.), 15.);
        assert_eq!(setting(pic, "scale", 1.), 2.);
        assert_eq!(setting(pic, "opacity", 1.), 0.4);
        assert_eq!(raster(pic), pixels);
    }
    #[test]
    fn pictures_turn_mirror_and_change_size() {
        let mut png = vec![];
        let mut pixels = image::RgbaImage::from_pixel(30, 10, image::Rgba([1, 2, 3, 255]));
        pixels.put_pixel(0, 0, image::Rgba([200, 0, 0, 255]));
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let text = clipping(&png, None).unwrap();
        let mut n = sexpr::parse(&text).unwrap();
        let keys = |n: &Sexpr| n.items().iter().skip(1).map(|c| c.key().to_string()).collect::<Vec<_>>().join(" ");
        assert_eq!(keys(&n), "at uuid data");
        assert_eq!(file(&n).unwrap(), png);
        assert!(set(&mut n, "Width", "5.08").unwrap() && set(&mut n, "Opacity", "0.5").unwrap() && set(&mut n, "Angle", "270").unwrap());
        assert_eq!(keys(&n), "at rotate scale opacity uuid data");
        assert_eq!(properties(&n).into_iter().map(|p| p.1).collect::<Vec<_>>(), ["2", "5.08", "1.6933", "270", "0.5"]);
        turn(&mut n, [10., 0.], 90.).unwrap();
        assert_eq!((n.get("at").unwrap().compact(), n.get("rotate").is_none()), ("(at 10 10)".into(), true));
        turn(&mut n, [10., 10.], 30.).unwrap();
        mirror(&mut n, Mirror::Horizontal).unwrap();
        assert_eq!(setting(&n, "rotate", 0.), 330.);
        let back = image::load_from_memory(&file(&n).unwrap()).unwrap().into_rgba8();
        assert_eq!((back.dimensions(), back.get_pixel(29, 0).0[0], back.get_pixel(0, 0).0[0]), ((30, 10), 200, 1));
        assert!(set(&mut n, "Opacity", "2").is_err() && set(&mut n, "Scale", "0").is_err() && !set(&mut n, "X", "0").unwrap());
        assert!(clipping(b"text", None).is_err());
    }

    #[test]
    fn board_picture_clip_matches_destination_version_and_dpi() {
        // Construct a minimal 1x1 PNG with pHYs = 3780 dots/m (modern 96 dpi vs legacy 94 dpi).
        let mut png = vec![];
        let pixels = image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 0, 0, 255]));
        pixels
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        // Splice a pHYs chunk (3780, 3780, unit=1) right after IHDR (8 + 25 = 33 bytes).
        let mut phys_body = Vec::with_capacity(13);
        phys_body.extend_from_slice(b"pHYs");
        phys_body.extend_from_slice(&3780u32.to_be_bytes());
        phys_body.extend_from_slice(&3780u32.to_be_bytes());
        phys_body.push(1);
        let mut crc = 0xffff_ffffu32;
        for &b in &phys_body {
            crc ^= u32::from(b);
            for _ in 0..8 {
                crc = if (crc & 1) != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        let crc = !crc;
        let mut with_phys = Vec::with_capacity(png.len() + 21);
        with_phys.extend_from_slice(&png[..33]);
        with_phys.extend_from_slice(&9u32.to_be_bytes());
        with_phys.extend_from_slice(&phys_body);
        with_phys.extend_from_slice(&crc.to_be_bytes());
        with_phys.extend_from_slice(&png[33..]);

        let layers = sexpr::parse(r#"(layers (0 "F.Cu" signal) (37 "F.SilkS" user))"#).unwrap();
        let modern = sexpr::parse(&clipping(&with_phys, Some((&layers, "F.SilkS", 20261031))).unwrap()).unwrap();
        assert_eq!(modern.get("version").unwrap().arg(0), "20261031");
        assert!(modern.get("image").unwrap().get("scale").is_none());

        let old = sexpr::parse(&clipping(&with_phys, Some((&layers, "F.SilkS", 20260206))).unwrap()).unwrap();
        assert_eq!(old.get("version").unwrap().arg(0), "20260206");
        let scale = old.get("image").unwrap().get("scale").unwrap().num(0).unwrap();
        assert!((scale - 94.0 / 96.0).abs() < 1e-5, "expected 94/96, got {scale}");

        // Legacy DPI display, properties, and tracing must all agree on 25.4 mm for a 96 px
        // 3780 dots/m PNG with scale 94/96 on a pre-20260623 board, while keeping stored scale.
        let mut png96 = vec![];
        image::RgbaImage::from_pixel(96, 96, image::Rgba([0, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png96), image::ImageFormat::Png)
            .unwrap();
        let mut with_phys96 = Vec::with_capacity(png96.len() + 21);
        with_phys96.extend_from_slice(&png96[..33]);
        with_phys96.extend_from_slice(&9u32.to_be_bytes());
        with_phys96.extend_from_slice(&phys_body);
        with_phys96.extend_from_slice(&crc.to_be_bytes());
        with_phys96.extend_from_slice(&png96[33..]);

        let old96 = sexpr::parse(&clipping(&with_phys96, Some((&layers, "F.SilkS", 20260206))).unwrap()).unwrap();
        let img96 = old96.get("image").unwrap();
        let props = properties_for(img96, true);
        let width: f64 = props.iter().find(|(k, _)| k == "Width").unwrap().1.parse().unwrap();
        assert!((width - 25.4).abs() < 1e-3, "legacy Width should be 25.4 mm, got {width}");
        let bx = box_of_for(img96, true).unwrap();
        assert!((bx.base_mm[0] * bx.scale - 25.4).abs() < 1e-4);
        let placed = Placed::read(img96, &HashMap::new(), 0.6, true).unwrap();
        assert!((placed.print.mm[0] - 25.4).abs() < 1e-4);
        let parsed = crate::engine::image_outlines::parse_image_node_with_dpi(img96, true).unwrap();
        assert!((parsed.size_mm[0] - 25.4).abs() < 1e-4);

        // PNG pHYs < 200 dots/m (e.g. 150 dots/m) must NOT truncate to integer cm (1*2.54=3 PPI);
        // KiCad GetLegacyPPI falls back to modern 4 PPI.
        let mut phys150 = Vec::with_capacity(13);
        phys150.extend_from_slice(b"pHYs");
        phys150.extend_from_slice(&150u32.to_be_bytes());
        phys150.extend_from_slice(&150u32.to_be_bytes());
        phys150.push(1);
        let mut crc150 = 0xffff_ffffu32;
        for &b in &phys150 {
            crc150 ^= u32::from(b);
            for _ in 0..8 {
                crc150 = if (crc150 & 1) != 0 { (crc150 >> 1) ^ 0xedb8_8320 } else { crc150 >> 1 };
            }
        }
        let mut with_phys150 = Vec::with_capacity(png96.len() + 21);
        with_phys150.extend_from_slice(&png96[..33]);
        with_phys150.extend_from_slice(&9u32.to_be_bytes());
        with_phys150.extend_from_slice(&phys150);
        with_phys150.extend_from_slice(&(!crc150).to_be_bytes());
        with_phys150.extend_from_slice(&png96[33..]);
        let mm150_legacy = pictures::size_with(&with_phys150, true).unwrap();
        let mm150_modern = pictures::size_with(&with_phys150, false).unwrap();
        assert!((mm150_legacy[0] - mm150_modern[0]).abs() < 1e-6);

        // Mirroring a 3900 dots/m PNG preserves raw pHYs verbatim so legacy width stays 25.4 mm.
        let mut png99 = vec![];
        image::RgbaImage::from_pixel(99, 99, image::Rgba([0, 0, 0, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png99), image::ImageFormat::Png)
            .unwrap();
        let mut phys3900 = Vec::with_capacity(13);
        phys3900.extend_from_slice(b"pHYs");
        phys3900.extend_from_slice(&3900u32.to_be_bytes());
        phys3900.extend_from_slice(&3900u32.to_be_bytes());
        phys3900.push(1);
        let mut crc3900 = 0xffff_ffffu32;
        for &b in &phys3900 {
            crc3900 ^= u32::from(b);
            for _ in 0..8 {
                crc3900 = if (crc3900 & 1) != 0 { (crc3900 >> 1) ^ 0xedb8_8320 } else { crc3900 >> 1 };
            }
        }
        let mut with_phys3900 = Vec::with_capacity(png99.len() + 21);
        with_phys3900.extend_from_slice(&png99[..33]);
        with_phys3900.extend_from_slice(&9u32.to_be_bytes());
        with_phys3900.extend_from_slice(&phys3900);
        with_phys3900.extend_from_slice(&(!crc3900).to_be_bytes());
        with_phys3900.extend_from_slice(&png99[33..]);
        let mirrored3900 = pictures::mirrored(&with_phys3900, true).unwrap();
        let mm3900 = pictures::size_with(&mirrored3900, true).unwrap();
        assert!((mm3900[0] - 25.4).abs() < 1e-4, "3900 dots/m PNG drifted on mirror: {}", mm3900[0]);

        // PNG pHYs = 100 dots/m (1 dot/cm) falls back to 300 PPI default in both modes.
        let mut phys100 = Vec::with_capacity(13);
        phys100.extend_from_slice(b"pHYs");
        phys100.extend_from_slice(&100u32.to_be_bytes());
        phys100.extend_from_slice(&100u32.to_be_bytes());
        phys100.push(1);
        let mut crc100 = 0xffff_ffffu32;
        for &b in &phys100 {
            crc100 ^= u32::from(b);
            for _ in 0..8 {
                crc100 = if (crc100 & 1) != 0 { (crc100 >> 1) ^ 0xedb8_8320 } else { crc100 >> 1 };
            }
        }
        let mut with_phys100 = Vec::with_capacity(png96.len() + 21);
        with_phys100.extend_from_slice(&png96[..33]);
        with_phys100.extend_from_slice(&9u32.to_be_bytes());
        with_phys100.extend_from_slice(&phys100);
        with_phys100.extend_from_slice(&(!crc100).to_be_bytes());
        with_phys100.extend_from_slice(&png96[33..]);
        let expected_300 = 96.0 * 25.4 / 300.0;
        assert!((pictures::size_with(&with_phys100, false).unwrap()[0] - expected_300).abs() < 1e-6);
        assert!((pictures::size_with(&with_phys100, true).unwrap()[0] - expected_300).abs() < 1e-6);

        // Pre-20261025 boards refuse non-zero Angle / Opacity != 1, allow clearing to 0 / 1,
        // keep vertical-axis mirror & footprint flip at rotate=0, and refuse slanted mirror.
        let mut img_node = sexpr::parse(r#"(image (at 10 20) (layer "F.SilkS"))"#).unwrap();
        img_node.items_mut().push(data(&with_phys96));
        assert!(set_for(&mut img_node, "Angle", "90", Some(20261024)).is_err());
        assert!(set_for(&mut img_node, "Opacity", "0.5", Some(20261024)).is_err());
        assert!(set_for(&mut img_node, "Angle", "0", Some(20261024)).is_ok());
        assert!(set_for(&mut img_node, "Opacity", "1", Some(20261024)).is_ok());
        assert!(set_for(&mut img_node, "Angle", "90", Some(20261025)).is_ok());
        assert!(set_for(&mut img_node, "Opacity", "0.5", Some(20261025)).is_ok());
        // Clearing an existing bad rotate/opacity on 20261024 is allowed for repair.
        assert!(set_for(&mut img_node, "Angle", "0", Some(20261024)).is_ok());
        assert!(set_for(&mut img_node, "Opacity", "1", Some(20261024)).is_ok());
        assert!(img_node.get("rotate").is_none());
        assert!(img_node.get("opacity").is_none());

        // Vertical-axis mirror (90°) and footprint flip on 20260206 emit no `(rotate 180)`.
        mirror_about_for(&mut img_node, 90., Some(20260206)).unwrap();
        assert!(img_node.get("rotate").is_none());
        flip_in_footprint_for(&mut img_node, Some(20260206)).unwrap();
        assert!(img_node.get("rotate").is_none());
        // Slanted mirror (45°) on 20261024 is refused, but allowed on 20261025.
        assert!(mirror_about_for(&mut img_node, 45., Some(20261024)).is_err());
        mirror_about_for(&mut img_node, 45., Some(20261025)).unwrap();
        assert_eq!(setting(&img_node, "rotate", 0.), 90.);

        // Quarter-turn pixel baking on pre-20261025 boards: asymmetric 96×48 PNG with
        // pHYs=(3780, 7560) and scale 94/96 on 20260206 rotated +90° becomes 48×96,
        // 12.7×25.4 mm, top-left pixel moves to bottom-left, no `(rotate ...)` key.
        let mut rect_px = image::RgbaImage::from_pixel(96, 48, image::Rgba([0, 0, 0, 255]));
        rect_px.put_pixel(0, 0, image::Rgba([255, 0, 0, 255]));
        let mut rect_png = vec![];
        rect_px
            .write_to(&mut std::io::Cursor::new(&mut rect_png), image::ImageFormat::Png)
            .unwrap();
        let mut phys_asym = Vec::with_capacity(13);
        phys_asym.extend_from_slice(b"pHYs");
        phys_asym.extend_from_slice(&3780u32.to_be_bytes());
        phys_asym.extend_from_slice(&7560u32.to_be_bytes());
        phys_asym.push(1);
        let mut crc_asym = 0xffff_ffffu32;
        for &b in &phys_asym {
            crc_asym ^= u32::from(b);
            for _ in 0..8 {
                crc_asym = if (crc_asym & 1) != 0 { (crc_asym >> 1) ^ 0xedb8_8320 } else { crc_asym >> 1 };
            }
        }
        let mut with_asym = Vec::with_capacity(rect_png.len() + 21);
        with_asym.extend_from_slice(&rect_png[..33]);
        with_asym.extend_from_slice(&9u32.to_be_bytes());
        with_asym.extend_from_slice(&phys_asym);
        with_asym.extend_from_slice(&(!crc_asym).to_be_bytes());
        with_asym.extend_from_slice(&rect_png[33..]);

        let mut qnode = sexpr::parse(r#"(image (at 10 20) (layer "F.SilkS"))"#).unwrap();
        put(&mut qnode, "scale", 94.0 / 96.0, 1.);
        qnode.items_mut().push(data(&with_asym));
        turn_for(&mut qnode, [10., 20.], 90., Some(20260206)).unwrap();
        assert!(qnode.get("rotate").is_none());
        let after_bytes = file(&qnode).unwrap();
        let after_img = image::load_from_memory(&after_bytes).unwrap().into_rgba8();
        assert_eq!(after_img.dimensions(), (48, 96));
        assert_eq!(after_img.get_pixel(0, 95).0, [255, 0, 0, 255]);
        let props_q = properties_for(&qnode, true);
        let w_q: f64 = props_q.iter().find(|(k, _)| k == "Width").unwrap().1.parse().unwrap();
        let h_q: f64 = props_q.iter().find(|(k, _)| k == "Height").unwrap().1.parse().unwrap();
        assert!((w_q - 12.7).abs() < 1e-3, "expected 12.7 mm, got {w_q}");
        assert!((h_q - 25.4).abs() < 1e-3, "expected 25.4 mm, got {h_q}");
        // Non-cardinal angle on 20261024 is refused for standalone board images.
        assert!(turn_for(&mut qnode, [10., 20.], 45., Some(20261024)).is_err());

        // Existing `(rotate 180)` mirrored about vertical (90°) or horizontal (0°) axis or flipped
        // left-right on 20260206 bakes the 180° turn into pixels and clears `(rotate 180)`.
        let mut r180 = sexpr::parse(r#"(image (at 10 20) (layer "F.SilkS") (rotate 180))"#).unwrap();
        r180.items_mut().push(data(&with_asym));
        mirror_about_for(&mut r180, 90., Some(20260206)).unwrap();
        assert!(r180.get("rotate").is_none());

        let mut r180_v = sexpr::parse(r#"(image (at 10 20) (layer "F.SilkS") (rotate 180))"#).unwrap();
        r180_v.items_mut().push(data(&with_asym));
        mirror_about_for(&mut r180_v, 0., Some(20260206)).unwrap();
        assert!(r180_v.get("rotate").is_none());

        let mut r180_lr = sexpr::parse(r#"(image (at 10 20) (layer "F.SilkS") (rotate 180))"#).unwrap();
        r180_lr.items_mut().push(data(&with_asym));
        mirror_for_board(&mut r180_lr, Mirror::Horizontal, Some(20260206)).unwrap();
        assert!(r180_lr.get("rotate").is_none());

        // Footprint child image odd-angle tie rule (+45° -> 0°, -45° -> 270°, +135° -> 90°, -135° -> 180°).
        let mut child = sexpr::parse(r#"(image (at 10 20) (layer "F.SilkS"))"#).unwrap();
        child.items_mut().push(data(&with_asym));
        turn_in_footprint_for(&mut child, [10., 20.], 45., Some(20260206)).unwrap();
        assert!(child.get("rotate").is_none());
        let d45 = image::load_from_memory(&file(&child).unwrap()).unwrap().into_rgba8();
        assert_eq!(d45.dimensions(), (96, 48));
        turn_in_footprint_for(&mut child, [10., 20.], -45., Some(20260206)).unwrap();
        assert!(child.get("rotate").is_none());
        let dm45 = image::load_from_memory(&file(&child).unwrap()).unwrap().into_rgba8();
        assert_eq!(dm45.dimensions(), (48, 96));
    }
}
