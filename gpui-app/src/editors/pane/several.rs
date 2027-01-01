//! The inspector for more than one selected item: what they have in common, set on all at once.
use super::*;

type Properties = Vec<(String, String, bool)>;
pub(super) type TypedProperties = Vec<(String, String, bool, bool)>;
pub(super) const DIFFERENT: &str = "(different)";

/// Whether `key` is a built-in length (mm) property for an item of `kind`.
/// Symbols and footprints can carry arbitrary custom `(property ...)` text fields
/// (e.g. `Width="10"`), so only their position coordinates `X`/`Y` are treated as lengths.
pub(super) fn is_length_property(kind: &str, key: &str) -> bool {
    if matches!(kind, "symbol" | "footprint") {
        return matches!(key, "X" | "Y");
    }
    if kind == "via stitching" && key == "Pitch" {
        return true;
    }
    matches!(
        key,
        "X" | "Y"
            | "Width"
            | "Height"
            | "Line width"
            | "Border width"
            | "Separator width"
            | "Soldermask margin"
            | "Size"
            | "Drill"
            | "Front backdrill size"
            | "Back backdrill size"
            | "Front finish size"
            | "Back finish size"
            | "Front finish depth"
            | "Back finish depth"
            | "Teardrop maximum length"
            | "Teardrop maximum width"
            | "Size X"
            | "Size Y"
            | "Hole size X"
            | "Hole size Y"
            | "Corner radius"
            | "Length in the package"
            | "Clearance"
            | "Mask expansion"
            | "Paste expansion"
            | "Thermal gap"
            | "Thermal spoke width"
            | "Offset X"
            | "Offset Y"
            | "Minimum width"
            | "Outline hatch pitch"
            | "Hatch width"
            | "Hatch gap"
            | "Thieving size"
            | "Thieving gap"
            | "Thieving line width"
            | "Text width"
            | "Text height"
            | "Text size"
            | "Thickness"
            | "Pin length"
            | "Diameter"
            | "Margin left"
            | "Margin top"
            | "Margin right"
            | "Margin bottom"
            | "Arrow length"
            | "Extension offset"
            | "Extension overshoot"
            | "Leader length"
            | "Major radius"
            | "Minor radius"
    ) || (kind == "table"
        && (key
            .strip_prefix("Width ")
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_uppercase()))
            || key
                .strip_prefix("Height ")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))))
        || (kind == "barcode" && matches!(key, "Margin X" | "Margin Y"))
        || (kind == "drill map" && key == "Symbol size")
        || (kind == "via" && key.starts_with("Size, "))
        || (kind == "zone" && is_pair(key))
}

/// Whether the length is two of them, x and y.
fn is_pair(key: &str) -> bool {
    key.starts_with("Pattern offset ")
}
/// With a semicolon between, and then a comma is a decimal one, or with a comma or a space.
fn halves(value: &str) -> Option<[&str; 2]> {
    let parts: Vec<&str> = match [';', ','].into_iter().find(|c| value.contains(*c)) {
        Some(between) => value.split(between).collect(),
        None => value.split_whitespace().collect(),
    };
    parts.try_into().ok()
}

/// The value as the inspector holds it: lengths as numbers, to be shown in whatever unit is in use.
pub(super) fn held(key: &str, value: String, is_length: bool) -> ui::PropertyValue {
    let number = |v: &str| v.trim().parse::<f64>().ok().filter(|v| v.is_finite());
    let read = match (is_length, is_pair(key)) {
        (false, _) => None,
        (true, false) => number(&value).map(ui::PropertyValue::NumberMm),
        (true, true) => halves(&value).and_then(|[x, y]| Some(ui::PropertyValue::PairMm([number(x)?, number(y)?]))),
    };
    read.unwrap_or(ui::PropertyValue::Text(value))
}

/// Like `is_length_property`, but excludes any key that belongs to a literal `(property ...)`
/// node on this item (e.g. a custom `Width="10"` field on a schematic `sheet`).
pub(super) fn is_length_property_with_custom(kind: &str, key: &str, custom: &[String]) -> bool {
    if custom.iter().any(|c| c == key) {
        return false;
    }
    is_length_property(kind, key)
}

/// The fields all have, with their value where it is the same, plus whether every selected
/// item treats that key as a built-in length in mm. Rows where one item treats the key as a
/// length and another treats it as plain text are dropped to prevent unit/type corruption.
pub(super) fn common_typed_with_custom(
    all: impl Iterator<Item = Result<(Properties, Vec<String>), String>>,
) -> Result<TypedProperties, String> {
    common_of(all.map(|entry| {
        let (fields, custom) = entry?;
        let kind = fields.iter().find(|f| f.0 == "Kind").map_or(String::new(), |f| f.1.clone());
        Ok((fields, Sort { kind, custom }))
    }))
}

/// What decides which fields of an item are lengths: its kind, and the names of its own `(property ...)` texts.
#[derive(Clone, Default)]
pub(super) struct Sort {
    pub(super) kind: String,
    pub(super) custom: Vec<String>,
}

/// As `common_typed_with_custom`, for fields that do not say the kind themselves.
pub(super) fn common_of(all: impl Iterator<Item = Result<(Properties, Sort), String>>) -> Result<TypedProperties, String> {
    let mut out: Option<TypedProperties> = None;
    for entry in all {
        let (fields, Sort { kind, custom }) = entry?;
        // If a custom `(property ...)` shares a key with an earlier built-in row (e.g. custom
        // `X` or `Y` on a symbol/footprint), keep only the later custom row since setters write
        // the custom property first.
        let mut last_idx: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
        for (i, (k, _, _)) in fields.iter().enumerate() {
            last_idx.insert(k.as_str(), i);
        }
        let typed: TypedProperties = fields
            .iter()
            .enumerate()
            .filter(|(i, (k, _, _))| {
                !custom.iter().any(|c| c == k) || last_idx.get(k.as_str()) == Some(i)
            })
            .map(|(_, (k, v, e))| {
                let len = is_length_property_with_custom(&kind, k, &custom);
                (k.clone(), v.clone(), *e, len)
            })
            .collect();
        let Some(out) = &mut out else {
            out = Some(typed);
            continue;
        };
        let theirs: std::collections::HashMap<&str, (&str, bool, bool)> =
            typed.iter().rev().map(|f| (f.0.as_str(), (f.1.as_str(), f.2, f.3))).collect();
        out.retain_mut(|f| {
            let Some((value, free, len)) = theirs.get(f.0.as_str()) else { return false };
            if f.3 != *len {
                return false;
            }
            if f.1 != *value {
                f.1 = DIFFERENT.into();
            }
            f.2 &= *free;
            true
        });
    }
    out.ok_or("Nothing is selected".into())
}

/// The fields all have, with their value where it is the same, plus whether every selected
/// item treats that key as a built-in length in mm.
#[cfg(test)]
pub(super) fn common_typed(all: impl Iterator<Item = Result<Properties, String>>) -> Result<TypedProperties, String> {
    common_typed_with_custom(all.map(|r| r.map(|p| (p, vec![]))))
}

/// The fields all have, with their value where it is the same.
#[cfg(test)]
pub(super) fn common(all: impl Iterator<Item = Result<Properties, String>>) -> Result<Properties, String> {
    common_typed(all).map(|v| v.into_iter().map(|(k, val, e, _)| (k, val, e)).collect())
}

/// As many are all read.
const BULK: usize = 256;
/// Of a larger selection: two of each kind, or when there is only one kind some from all over it. Neighbours are alike
/// more often than not, so the first ones would say little about the rest.
fn sample(all: impl Iterator<Item = (u64, &'static str)>) -> Vec<u64> {
    let all: Vec<_> = all.collect();
    let Some(&(_, first)) = all.first() else { return vec![] };
    if all.iter().all(|i| i.1 == first) {
        let most = if matches!(first, "footprint" | "symbol" | "zone" | "sheet" | "table") { 16 } else { BULK };
        let count = most.min(all.len());
        return (0..count).map(|k| all[k * (all.len() - 1) / (count - 1).max(1)].0).collect();
    }
    let mut of: HashMap<&str, usize> = HashMap::new();
    let two = all.into_iter().filter(|i| {
        let n = of.entry(i.1).or_default();
        *n += 1;
        *n <= 2
    });
    two.map(|i| i.0).take(32).collect()
}

/// The fields of all that is chosen, and whether a net in them is still to be looked up. A field that someone
/// gave a symbol can be called `Net` too, and is none.
pub(super) fn fields_typed(sheet: &mut Sheet) -> Result<(TypedProperties, bool), String> {
    let _span = crate::profiler::scope("edit", "fields_typed");
    let Sheet { doc, tools, .. } = sheet;
    let known = tools.selection.is_empty() || doc.nets_wanted().is_none();
    let mut later = false;
    // Reading an item takes two readings of its text, of a footprint a tenth of a millisecond each.
    let iter_ids = match tools.selection.len() {
        0..=BULK => tools.selection.iter().copied().collect(),
        _ => sample(tools.selection.iter().filter_map(|&id| Some((id, doc.word_of(id).ok()?)))),
    };
    let mut fields = common_typed_with_custom(iter_ids.into_iter().map(|id| {
        let props = doc.properties_now(id, known)?;
        let custom = doc.custom_property_names(id);
        // Its own field of that name is shown instead.
        later |= !known && !custom.iter().any(|c| c == "Net")
            && props.iter().any(|p| p.0 == "Net" && !p.2 && p.1 == crate::engine::NET_LATER);
        Ok((props, custom))
    }))?;
    // What it has in common with the others is not known either.
    if later {
        fields.iter_mut().filter(|f| f.0 == "Net" && !f.2).for_each(|f| f.1 = crate::engine::NET_LATER.into());
    }
    Ok((fields, later))
}

pub(super) fn is_length_for_target(sheet: &mut Sheet, id: u64, key: &str) -> bool {
    let ids: Vec<u64> = if sheet.tools.selection.len() > 1 && sheet.tools.selection.contains(&id) {
        sheet.tools.selection.iter().copied().collect()
    } else {
        vec![id]
    };
    !ids.is_empty()
        && ids.into_iter().all(|target| {
            let custom = sheet.doc.custom_property_names(target);
            sheet
                .doc
                .properties_now(target, false)
                .ok()
                .and_then(|props| props.into_iter().find(|f| f.0 == "Kind").map(|f| f.1))
                .is_some_and(|kind| is_length_property_with_custom(&kind, key, &custom))
        })
}

/// Convert a typed property value to mm when `is_length` is true; empty strings pass through
/// so optional length fields (such as solder mask margin or pad clearance) can be cleared.
pub(super) fn parse_property_value(key: &str, raw: &str, is_length: bool, unit: crate::engine::LengthUnit) -> Result<String, String> {
    if !is_length || raw.trim().is_empty() {
        return Ok(raw.to_owned());
    }
    if is_pair(key) {
        let [x, y] = halves(raw).ok_or("Expected two lengths, as in 1.5; -2.5")?;
        return Ok(format!("{}, {}", in_mm(x, unit)?, in_mm(y, unit)?));
    }
    in_mm(raw, unit)
}
fn in_mm(raw: &str, unit: crate::engine::LengthUnit) -> Result<String, String> {
    let mm = crate::engine::length_in(raw, unit)?;
    let rounded = (mm * 1e6).round() / 1e6;
    let clean = if rounded == 0.0 { 0.0 } else { rounded };
    Ok(format!("{clean}"))
}

/// What to say when copper was given the net `wanted`, and these are the nets it has now.
/// Copper joined to a pad has the net of the pad, as in KiCad.
fn kept(now: &[String], wanted: &str) -> Option<String> {
    let mut others = now.iter().filter(|n| *n != wanted);
    let first = others.next()?;
    let (count, name) = (1 + others.clone().count(), crate::engine::net_shown(first));
    let net = if name.is_empty() { "stays without a net".to_owned() } else { format!("stays on {name}") };
    Some(match now.len() {
        1 => format!("This {net}, like the copper it is joined to"),
        all if others.all(|n| n == first) => format!("{count} of {all} {net}, like the copper joined to them").replace("stays", if count == 1 { "stays" } else { "stay" }),
        all => format!("{count} of {all} keep their nets, those of the copper joined to them"),
    })
}

fn is_net(key: &str) -> bool {
    key == "Net" || key == crate::engine::NEW_NET
}

impl KicadBloodPane {
    /// What became of the nets that these edits of a board gave to copper, when not what was asked for.
    pub(super) fn net_kept(&mut self, edits: &[Edit]) -> Option<String> {
        if self.mode() != EditorMode::Pcb {
            return None;
        }
        let asked: Vec<(u64, &str)> = edits.iter().flat_map(|e| match e {
            Edit::SetProperty { id, key, value } if is_net(key) => vec![(*id, value.as_str())],
            Edit::SetProperties { changes } => changes.iter().filter(|c| is_net(&c.1)).map(|c| (c.0, c.2.as_str())).collect(),
            _ => vec![],
        }).collect();
        let wanted = asked.first()?.1;
        let sheet = self.sheet().ok()?;
        let now: Vec<String> = asked.iter().filter_map(|a| Some(sheet.doc.properties(a.0).ok()?.into_iter().find(|p| p.0 == "Net")?.1)).collect();
        kept(&now, wanted)
    }
    /// On every selected item when this is one of them.
    pub(super) fn set_property(&mut self, id: u64, key: String, value: String) {
        let ids: Vec<u64> = self.sheet().map(|s| s.tools.selection.iter().copied().collect()).unwrap_or_default();
        self.commit(vec![if ids.len() > 1 && ids.contains(&id) {
            Edit::SetProperties { changes: ids.into_iter().map(|id| (id, key.clone(), value.clone())).collect() }
        } else {
            Edit::SetProperty { id, key, value }
        }]);
    }

    /// Like `set_property`, interpreting typed length fields in the active display unit.
    /// Returns `false` if length parsing failed (after surfacing the error message).
    pub(super) fn set_property_in_unit(&mut self, id: u64, key: String, value: String) -> bool {
        let unit = self.ui.status_bar.unit();
        let is_length = self.sheet().ok().is_some_and(|s| is_length_for_target(s, id, &key));
        match parse_property_value(&key, &value, is_length, unit) {
            Ok(converted) => {
                self.set_property(id, key, converted);
                true
            }
            Err(e) => {
                self.say(Err(e));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn of_many_items_a_few_from_all_over_are_read() {
        let all = |kind: &'static str| (0..20_000u64).map(move |id| (id, kind));
        let tracks = sample(all("track"));
        assert_eq!((tracks.len(), tracks[0], tracks[BULK - 1]), (BULK, 0, 19_999));
        assert!(tracks.windows(2).all(|w| w[1] - w[0] < 100), "no stretch is left out");
        // One of these takes as long to read as a hundred tracks.
        assert_eq!(sample(all("footprint")).len(), 16);
        let mixed = all("track").map(|(id, kind)| (id, if id % 1000 == 999 { "via" } else { kind }));
        assert_eq!(sample(mixed), [0, 1, 999, 1999]);
        assert_eq!(sample([(5, "zone")].into_iter()), [5]);
        assert!(sample(std::iter::empty()).is_empty());
    }
    #[test]
    fn a_net_that_did_not_change_is_said() {
        let of = |now: &[&str]| kept(&now.iter().map(|n| n.to_string()).collect::<Vec<_>>(), "GND");
        assert_eq!(of(&["GND", "GND"]), None);
        assert_eq!(of(&["/A{slash}B"]).unwrap(), "This stays on /A/B, like the copper it is joined to");
        assert_eq!(of(&["GND", "VCC"]).unwrap(), "1 of 2 stays on VCC, like the copper joined to them");
        assert_eq!(of(&["VCC", "VCC", "GND"]).unwrap(), "2 of 3 stay on VCC, like the copper joined to them");
        assert_eq!(of(&["VCC", "+5V"]).unwrap(), "2 of 2 keep their nets, those of the copper joined to them");
    }

    #[test]
    fn only_what_all_have_is_shown() {
        let f = |k: &str, v: &str, e| (k.to_string(), v.to_string(), e);
        let a = vec![f("Kind", "symbol", false), f("X", "1", true), f("Reference", "R1", true), f("Value", "1k", true), f("Unit", "A", true)];
        let b = vec![f("Kind", "symbol", false), f("X", "2", true), f("Reference", "R2", true), f("Value", "1k", true)];
        assert_eq!(common([Ok(a.clone()), Ok(b)].into_iter()).unwrap(), [
            f("Kind", "symbol", false),
            f("X", DIFFERENT, true),
            f("Reference", DIFFERENT, true),
            f("Value", "1k", true),
        ]);
        assert_eq!(common([Ok(a.clone())].into_iter()).unwrap(), a);
        assert!(common([].into_iter()).is_err());
    }

    #[test]
    fn length_classification_respects_item_kind_and_mixed_selection() {
        assert!(is_length_property("track", "Width"));
        assert!(is_length_property("via", "Size"));
        assert!(is_length_property("via", "Drill"));
        assert!(is_length_property("pad", "Corner radius"));
        assert!(!is_length_property("pad", "Corner radius, %"));
        assert!(!is_length_property("track", "Angle"));
        assert!(is_length_property("symbol", "X"));
        assert!(is_length_property("symbol", "Y"));
        // Custom symbol/footprint fields named like lengths stay plain text.
        assert!(!is_length_property("symbol", "Width"));
        assert!(!is_length_property("footprint", "Width"));
        // Table column widths ("Width A") and row heights ("Height 1") are lengths,
        // while "Row lines" / "Column lines" are yes/no choices.
        assert!(is_length_property("table", "Width A"));
        assert!(is_length_property("table", "Width AA"));
        assert!(is_length_property("table", "Height 1"));
        assert!(is_length_property("table", "Height 12"));
        assert!(!is_length_property("table", "Row lines"));
        assert!(!is_length_property("table", "Column lines"));
        assert!(!is_length_property("symbol", "Width A"));

        // Barcode and drill map kind-scoped length fields.
        assert!(is_length_property("barcode", "Margin X"));
        assert!(is_length_property("barcode", "Margin Y"));
        assert!(!is_length_property("symbol", "Margin X"));
        assert!(!is_length_property("track", "Margin X"));
        assert!(is_length_property("drill map", "Symbol size"));
        assert!(!is_length_property("symbol", "Symbol size"));
        assert!(!is_length_property("track", "Symbol size"));

        // Normal sheet Width/Height are dimensional; custom sheet (property "Width" "10") is text.
        assert!(is_length_property_with_custom("sheet", "Width", &[]));
        assert!(is_length_property_with_custom("sheet", "Height", &[]));
        assert!(!is_length_property_with_custom("sheet", "Width", &["Width".into()]));
        assert!(is_length_property_with_custom("sheet", "Height", &["Width".into()]));

        // Custom X on a symbol/footprint shadows the built-in position X: keep only the custom text row.
        let sym_custom_x = vec![
            ("Kind".into(), "symbol".into(), false),
            ("X".into(), "10".into(), true),
            ("Y".into(), "20".into(), true),
            ("X".into(), "custom-x".into(), true),
        ];
        let deduped = common_typed_with_custom([Ok((sym_custom_x, vec!["X".into()]))].into_iter()).unwrap();
        let x_rows: Vec<_> = deduped.iter().filter(|r| r.0 == "X").collect();
        assert_eq!(x_rows.len(), 1);
        assert_eq!(x_rows[0], &("X".into(), "custom-x".into(), true, false));
        let y_row = deduped.iter().find(|r| r.0 == "Y").unwrap();
        assert_eq!(y_row, &("Y".into(), "20".into(), true, true));

        let f = |k: &str, v: &str, e| (k.to_string(), v.to_string(), e);
        let track1 = vec![f("Kind", "track", false), f("Width", "0.254", true)];
        let track2 = vec![f("Kind", "track", false), f("Width", "0.508", true)];
        let fp = vec![f("Kind", "footprint", false), f("Width", "0.254", true)];

        // Two tracks: Width is DIFFERENT but still a length.
        let both_tracks = common_typed([Ok(track1.clone()), Ok(track2)].into_iter()).unwrap();
        assert_eq!(both_tracks[1], ("Width".into(), DIFFERENT.into(), true, true));

        // Mixed track + footprint with custom Width="0.254" (both orders): conflicting Width row is dropped.
        let mixed_ab = common_typed([Ok(track1.clone()), Ok(fp.clone())].into_iter()).unwrap();
        assert!(!mixed_ab.iter().any(|r| r.0 == "Width"));
        let mixed_ba = common_typed([Ok(fp), Ok(track1)].into_iter()).unwrap();
        assert!(!mixed_ba.iter().any(|r| r.0 == "Width"));
    }

    #[test]
    fn property_value_conversion_uses_active_unit_only_for_lengths() {
        use crate::engine::LengthUnit;
        assert_eq!(parse_property_value("Width", "10", true, LengthUnit::Mil).unwrap(), "0.254");
        assert_eq!(parse_property_value("Width", "0.01", true, LengthUnit::In).unwrap(), "0.254");
        assert_eq!(parse_property_value("Width", "10 + 1mm", true, LengthUnit::Mil).unwrap(), "1.254");
        // Custom symbol Width="10" must stay verbatim text in mil/in modes.
        assert_eq!(parse_property_value("Width", "10", false, LengthUnit::Mil).unwrap(), "10");
        assert_eq!(parse_property_value("Width", "10", false, LengthUnit::In).unwrap(), "10");
        // Clearing an optional length field passes through empty.
        assert_eq!(parse_property_value("Width", "", true, LengthUnit::Mil).unwrap(), "");
        assert!(parse_property_value("Width", "not_a_length", true, LengthUnit::Mil).is_err());
    }

    /// A hatched zone's offset on a layer: two lengths in one row, from the engine and back to it.
    #[test]
    fn a_pattern_offset_is_two_lengths_in_the_unit_in_use() {
        use ui::PropertyValue::{PairMm, Text};
        let key = "Pattern offset F.Cu";
        assert!(is_length_property("zone", key) && !is_length_property("footprint", key));
        assert!(!is_length_property_with_custom("zone", key, &[key.to_owned()]));
        for (unit, typed, mm) in [
            (LengthUnit::Mil, "10, -5", "0.254, -0.127"),
            (LengthUnit::In, ".01 -.005", "0.254, -0.127"),
            (LengthUnit::Mil, "1mm; 10 mil", "1, 0.254"),
            (LengthUnit::Mm, "0.5, 0.25", "0.5, 0.25"),
            (LengthUnit::In, "1,5mm; -0,5mm", "1.5, -0.5"),
            (LengthUnit::Mil, "", ""),
        ] {
            assert_eq!(parse_property_value(key, typed, true, unit).unwrap(), mm, "{typed}");
        }
        for bad in ["10", "1, 2, 3", "a, b"] {
            assert!(parse_property_value(key, bad, true, LengthUnit::Mil).is_err(), "{bad}");
        }
        assert_eq!(held(key, String::new(), true), Text(String::new()));
        assert_eq!(held(key, DIFFERENT.into(), true), Text(DIFFERENT.into()));

        let dir = std::env::temp_dir().join(format!("pattern-offset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("z.kicad_pcb");
        std::fs::write(&path, r#"(kicad_pcb (version 20260826) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
(zone (net "") (layer "F.Cu") (uuid "33333333-3333-4333-8333-333333333301") (hatch edge 0.5) (connect_pads (clearance 0.5)) (min_thickness 0.25) (fill (mode hatch) (thermal_gap 0.5) (thermal_bridge_width 0.5) (hatch_thickness 1) (hatch_gap 1.5) (hatch_orientation 0)) (polygon (pts (xy 0 0) (xy 20 0) (xy 20 20) (xy 0 20)))))"#).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let zone = doc.hits_seen([0., 10.], 0.1, &scene).unwrap()[0];
        let row = |doc: &mut Document| common_typed(std::iter::once(doc.properties(zone))).unwrap().into_iter().find(|f| f.0 == key).unwrap();
        assert_eq!(row(&mut doc).1, "");
        assert!(row(&mut doc).3);
        for unit in [LengthUnit::Mil, LengthUnit::In, LengthUnit::Mm] {
            let typed = match unit {
                LengthUnit::Mil => "10, -5",
                LengthUnit::In => "0.01, -0.005",
                LengthUnit::Mm => "0.254, -0.127",
            };
            let value = parse_property_value(key, typed, true, unit).unwrap();
            doc.apply(&Edit::SetProperty { id: zone, key: key.into(), value }).unwrap();
            let (_, value, _, is_length) = row(&mut doc);
            let shown = held(key, value, is_length);
            assert_eq!(shown, PairMm([0.254, -0.127]));
            // What the prompt opens with is what was typed, so that Enter on it changes nothing.
            assert_eq!(shown.prompt_seed(unit).unwrap(), typed);
        }
        assert_eq!(PairMm([0.254, -0.127]).display(LengthUnit::Mil), "10 mil, -5 mil");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The rows of an item that are not told apart as the board does it: a length is what takes `0.5mm`
    /// and does not take just any word.
    fn told_wrong(doc: &mut Document, id: u64) -> Vec<(String, String, bool)> {
        let (fields, custom) = (doc.properties(id).unwrap(), doc.custom_property_names(id));
        let kind = fields.iter().find(|f| f.0 == "Kind").unwrap().1.clone();
        let mut takes = |key: &str, value: String| doc.tried(id, &[(key.to_owned(), value)]).is_ok();
        fields.iter().filter(|f| f.2 && !custom.contains(&f.0)).filter_map(|(key, now, _)| {
            let now = if now.is_empty() { "0.5" } else { now };
            let long = !takes(key, "junk".into())
                && (takes(key, format!("{now}mm")) || takes(key, format!("{}mm", now.replace(", ", "mm, "))) || takes(key, format!("{now}mm, {now}mm")));
            (long != is_length_property(&kind, key)).then(|| (kind.clone(), key.clone(), long))
        }).collect()
    }

    #[test]
    fn every_length_that_the_board_takes_is_known_as_one() {
        let dir = std::env::temp_dir().join(format!("lengths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("l.kicad_pcb");
        let id = |n: u32| format!("33333333-3333-4333-8333-3333333333{n:02}");
        let zone = |n: u32, at: u32, fill: &str| format!("(zone (net \"\") (layer \"F.Cu\") (uuid \"{}\") (hatch edge 0.5) (connect_pads (clearance 0.5)) (min_thickness 0.25) (fill {fill} (thermal_gap 0.5) (thermal_bridge_width 0.5) (smoothing fillet) (radius 1)) (polygon (pts (xy {at} 0) (xy {} 0) (xy {} 20) (xy {at} 20))))", id(n), at + 20, at + 20);
        let board = format!(
            "(kicad_pcb (version 20260826) (generator \"pcbnew\") (general (thickness 1.6)) (paper \"A4\") (layers (0 \"F.Cu\" signal) (4 \"In1.Cu\" signal) (6 \"In2.Cu\" signal) (2 \"B.Cu\" signal) (5 \"F.SilkS\" user))\n\
             (footprint \"J\" (layer \"F.Cu\") (uuid \"{}\") (at 15 50) (property \"Reference\" \"J1\" (at 0 0) (layer \"F.SilkS\")) (pad \"1\" thru_hole roundrect (at 0 0) (size 2 2) (drill 1) (layers \"*.Cu\") (roundrect_rratio 0.25) (uuid \"{}\")))\n\
             (gr_rect (start 40 40) (end 50 50) (stroke (width 0.2) (type solid)) (fill no) (layer \"F.Cu\") (uuid \"{}\"))\n\
             (gr_text \"T\" (at 60 50) (layer \"F.SilkS\") (uuid \"{}\") (effects (font (size 1 1) (thickness 0.15))))\n\
             (segment (start 5 60) (end 25 60) (width 0.2) (layer \"F.Cu\") (net \"\") (uuid \"{}\"))\n\
             (via (at 70 50) (size 1.2) (drill 0.6) (layers \"F.Cu\" \"B.Cu\") (net \"\") (uuid \"{}\"))\n{}\n{}\n{})",
            id(1), id(2), id(3), id(4), id(5), id(6), zone(7, 100, "yes"), zone(8, 130, "(mode hatch) (hatch_thickness 1) (hatch_gap 1.5) (hatch_orientation 0)"), zone(9, 160, "(mode thieving) (thieving (type dots) (size 0.5) (gap 1) (width 0.3))")
        );
        std::fs::write(&path, board).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let at = |doc: &mut Document, p: [f64; 2]| doc.hits_seen(p, 0.1, &scene).unwrap();
        let via = at(&mut doc, [70., 50.])[0];
        let part = doc.pad_at([15., 50.], 0., "F.Cu").unwrap().unwrap().0;
        let pad = doc.own_pads(part)[0];
        // Everything that brings rows of its own.
        for (key, value) in [("Teardrops", "yes"), ("Backdrill from the front", "yes"), ("Back hole finish", "counterbore")] {
            for on in [via, pad] {
                doc.apply(&Edit::SetProperty { id: on, key: key.into(), value: value.into() }).unwrap_or_else(|e| panic!("{key}: {e}"));
            }
        }
        doc.apply(&Edit::SetProperty { id: via, key: "Sizes".into(), value: "of its own on each layer".into() }).unwrap();
        let mut seen = 0;
        for id in [via, pad, at(&mut doc, [45., 40.])[0], at(&mut doc, [60., 50.])[0], at(&mut doc, [10., 60.])[0], at(&mut doc, [100., 10.])[0], at(&mut doc, [130., 10.])[0], at(&mut doc, [160., 10.])[0]] {
            assert_eq!(told_wrong(&mut doc, id), []);
            seen += common_typed(std::iter::once(doc.properties(id))).unwrap().iter().filter(|f| f.3).count();
        }
        assert!(seen > 50, "{seen}");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The same for one item of each sort in the boards of `KICAD_TEST_BOARDS`, parted by colons.
    #[test]
    #[ignore = "KICAD_TEST_BOARDS=a.kicad_pcb:b.kicad_pcb and KICAD_BLOOD_LIB"]
    fn every_length_of_these_boards_is_known_as_one() {
        for path in crate::test_files::listed("KICAD_TEST_BOARDS").iter().map(String::as_str) {
            let mut doc = Document::open(Path::new(path)).unwrap();
            let ids: Vec<u64> = doc.scene().unwrap().items().iter().map(|i| i.id).collect();
            let mut sorts = HashSet::new();
            let mut wrong = HashSet::new();
            for id in ids {
                let Ok(fields) = doc.properties(id) else { continue };
                let names: Vec<String> = fields.into_iter().map(|f| if f.0 == "Kind" { f.1 } else { f.0 }).collect();
                if sorts.insert(names) {
                    wrong.extend(told_wrong(&mut doc, id));
                }
            }
            println!("{path}: {} sorts", sorts.len());
            assert_eq!(wrong, HashSet::new(), "{path}");
        }
    }
}
