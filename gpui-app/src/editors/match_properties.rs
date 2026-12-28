//! KiCad's Match Properties: which settings of an item go over to another, by the names KiCad keeps them under
//! (`match_properties.cpp`), and what that changes of the other one.
/// Name, value, and whether it can be edited.
pub type Properties = Vec<(String, String, bool)>;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A setting as `family/name`, or `common/name` for what several kinds have.
pub type Keys = BTreeSet<String>;
/// The name in KiCad, and ours in the inspector.
type Named = (&'static str, &'static str);

const COMMON: &str = "common";
/// What only one kind of item has.
const OWN: [(&str, &str, &[Named]); 13] = [
    ("route", "Tracks and arcs", &[("Layer", "Layer")]),
    ("via", "Vias", &[
        ("Diameter", "Size"), ("Hole", "Drill"), ("Front Tenting", "Front tented"), ("Back Tenting", "Back tented"), ("Front Covering", "Front covered"),
        ("Back Covering", "Back covered"), ("Front Plugging", "Front plugged"), ("Back Plugging", "Back plugged"), ("Capping", "Capped"), ("Filling", "Filled"),
    ]),
    ("pad", "Pads", &[
        ("Clearance Override", "Clearance"), ("Solderpaste Margin Override", "Paste expansion"), ("Solderpaste Margin Ratio Override", "Paste expansion, %"),
        ("Zone Connection Style", "Joins zones by"), ("Thermal Relief Spoke Width", "Thermal spoke width"), ("Thermal Relief Spoke Angle", "Thermal spoke angle"),
        ("Thermal Relief Gap", "Thermal gap"),
    ]),
    ("shape", "Drawn shapes", &[("Line Style", "Line style"), ("Fill", "Fill")]),
    ("text", "Texts", &[("Visible", "Visible"), ("Keep Upright", "Keep upright")]),
    ("textbox", "Text boxes", &[
        ("Border", "Border"), ("Border Style", "Border style"), ("Border Width", "Width"),
        ("Margin Left", "Margin left"), ("Margin Top", "Margin top"), ("Margin Right", "Margin right"), ("Margin Bottom", "Margin bottom"),
    ]),
    ("dimension", "Dimensions", &[
        ("Units", "Units"), ("Units Format", "Unit shown"), ("Precision", "Precision"), ("Suppress Trailing Zeroes", "Drop end zeros"), ("Arrow Direction", "Arrows"),
        ("Line Thickness", "Line width"), ("Arrow Length", "Arrow length"), ("Extension Line Offset", "Extension offset"), ("Text Position", "Text place"),
    ]),
    ("zone", "Zones", &[
        ("Fill Mode", "Fill mode"), ("Hatch Orientation", "Hatch orientation"), ("Hatch Width", "Hatch width"), ("Hatch Gap", "Hatch gap"),
        ("Hatch Minimum Hole Ratio", "Hatch minimum hole ratio"), ("Smoothing Effort", "Hatch smoothing effort"), ("Smoothing Amount", "Hatch smoothing amount"),
        ("Thieving Pattern", "Thieving pattern"), ("Thieving Element Size", "Thieving size"), ("Thieving Gap", "Thieving gap"), ("Thieving Line Width", "Thieving line width"),
        ("Thieving Stagger", "Thieving stagger"), ("Thieving Orientation", "Thieving orientation"), ("Remove Islands", "Remove islands"), ("Minimum Island Area", "Minimum island area"),
    ]),
    ("rule_area", "Rule areas", &[
        ("Keep Out Tracks", "Keep out tracks"), ("Keep Out Vias", "Keep out vias"), ("Keep Out Pads", "Keep out pads"),
        ("Keep Out Zone Fills", "Keep out zone fills"), ("Keep Out Footprints", "Keep out footprints"),
    ]),
    ("table", "Tables", &[
        ("External Border", "Outer border"), ("Header Border", "Header line"), ("Border Style", "Border style"), ("Row Separators", "Row lines"),
        ("Cell Separators", "Column lines"), ("Separators Width", "Separator width"), ("Separators Style", "Separator style"),
    ]),
    ("target", "Targets", &[("Size", "Size"), ("Shape", "Target shape")]),
    ("reference_image", "Pictures", &[]),
    ("barcode", "Barcodes", &[("Show Text", "Show text"), ("Width", "Width"), ("Height", "Height")]),
];
/// What means the same in several kinds: with its name in each of them.
const SHARED: [(&str, &[Named]); 13] = [
    ("Layer", &[("barcode", "Layer"), ("dimension", "Layer"), ("shape", "Layer"), ("table", "Layer"), ("target", "Layer"), ("text", "Layer"), ("textbox", "Layer"), ("reference_image", "Layer")]),
    ("Line Width", &[("route", "Width"), ("shape", "Width"), ("table", "Border width"), ("target", "Width")]),
    ("Soldermask", &[("route", "Soldermask opening"), ("shape", "Soldermask opening")]),
    ("Soldermask Margin Override", &[("pad", "Mask expansion"), ("route", "Soldermask margin"), ("shape", "Soldermask margin")]),
    ("Font", &[("dimension", "Font"), ("text", "Font"), ("textbox", "Font")]),
    ("Text Width", &[("dimension", "Text width"), ("text", "Text width"), ("textbox", "Text width")]),
    ("Text Height", &[("dimension", "Text height"), ("text", "Text height"), ("textbox", "Text height")]),
    ("Bold", &[("dimension", "Bold"), ("text", "Bold"), ("textbox", "Bold")]),
    ("Italic", &[("dimension", "Italic"), ("text", "Italic"), ("textbox", "Italic")]),
    ("Horizontal Justification", &[("dimension", "Aligned across"), ("text", "Aligned across"), ("textbox", "Aligned across")]),
    ("Vertical Justification", &[("text", "Aligned along"), ("textbox", "Aligned along")]),
    ("Knockout", &[("barcode", "Knockout"), ("text", "Knockout"), ("textbox", "Knockout")]),
    // Last: the size of the letters and bold ones can change it. As in KiCad, an automatic one goes over as what it comes to.
    ("Text Thickness", &[("dimension", "Thickness"), ("text", "Thickness"), ("textbox", "Thickness")]),
];
/// What KiCad copies until something else is chosen.
const USUAL: [&str; 16] = [
    "common/Layer", "common/Line Width", "shape/Fill", "common/Soldermask", "common/Soldermask Margin Override", "common/Font", "common/Text Width",
    "common/Text Height", "common/Text Thickness", "common/Bold", "common/Italic", "shape/Line Style", "via/Diameter", "via/Hole", "zone/Fill Mode", "table/Border Style",
];

pub fn usual() -> Keys {
    USUAL.map(str::to_owned).into()
}
/// KiCad's name for this kind of item. `None` for one that has nothing to give.
pub fn family(of: &Properties) -> Option<&'static str> {
    let has = |key: &str| of.iter().any(|p| p.0 == key);
    Some(match of.iter().find(|p| p.0 == "Kind")?.1.as_str() {
        "track" => "route",
        "via" => "via",
        "pad" => "pad",
        "zone" if has("Keep out tracks") => "rule_area",
        // One made by the board itself is not set by hand.
        "zone" => "zone",
        "text" => "text",
        "text box" => "textbox",
        "dimension" => "dimension",
        "table" => "table",
        "target" => "target",
        "barcode" => "barcode",
        "picture" => "reference_image",
        "graphic" if has("Line style") => "shape",
        _ => return None,
    })
}
pub fn title(family: &str) -> &'static str {
    OWN.iter().find(|f| f.0 == family).map_or("Items", |f| f.1)
}
/// The settings that this kind of item can give: the key of each, and ours for the person to read.
pub fn offers(family: &str) -> Vec<(String, &'static str)> {
    let own = OWN.iter().filter(|f| f.0 == family).flat_map(|f| f.2).map(|(k, ours)| (format!("{family}/{k}"), *ours));
    let shared = SHARED.iter().filter_map(|(k, all)| Some((format!("{COMMON}/{k}"), all.iter().find(|n| n.0 == family)?.1)));
    let mut out: Vec<_> = own.chain(shared).collect();
    out.sort_by_key(|o| o.1);
    out
}
pub fn count(family: &str, on: &Keys) -> usize {
    offers(family).iter().filter(|o| on.contains(&o.0)).count()
}
/// Whether the two have anything in common.
pub fn fit(from: &str, to: &str) -> bool {
    from == to || SHARED.iter().any(|(_, all)| [from, to].iter().all(|f| all.iter().any(|n| n.0 == *f)))
}

/// The values to give to an item of the kind `to`, under our names there.
fn values(source: &Properties, to: &str, on: &Keys) -> Vec<(&'static str, String)> {
    let Some(from) = family(source) else { return vec![] };
    let own = OWN.iter().filter(|f| f.0 == from && from == to).flat_map(|f| f.2).filter(|n| on.contains(&format!("{from}/{}", n.0))).map(|n| (n.1, n.1));
    let shared = SHARED.iter().filter(|s| on.contains(&format!("{COMMON}/{}", s.0))).filter_map(|(_, all)| {
        let of = |f: &str| all.iter().find(|n| n.0 == f).map(|n| n.1);
        Some((of(from)?, of(to)?))
    });
    let value = |key: &str| source.iter().find(|p| p.0 == key && p.2).map(|p| p.1.clone());
    own.chain(shared)
        .filter_map(|(here, there)| Some((there, value(here)?)))
        .collect()
}

/// What makes `target` like `source`. `tried` says what the target is like after some changes, or why it cannot
/// be. One setting can open the way for another, so they go round until none moves; what the target then does not
/// have is left out. What it refuses is an error within one kind, and left out between two.
pub fn changes(source: &Properties, target: &Properties, on: &Keys, tried: &mut dyn FnMut(&[(String, String)]) -> Result<Properties, String>) -> Result<Vec<(String, String)>, String> {
    let (Some(from), Some(to)) = (family(source), family(target)) else { return Ok(vec![]) };
    let mut left = values(source, to, on);
    let mut now = target.clone();
    let mut done: Vec<(String, String)> = vec![];
    let is = |p: &Properties, key: &str| p.iter().find(|p| p.0 == key && p.2).map(|p| p.1.clone());
    loop {
        let (before, mut why) = (left.len(), None);
        left.retain(|(key, value)| {
            match is(&now, key) {
                None => return true,
                Some(v) if v == *value => return false,
                _ => {}
            }
            done.push((key.to_string(), value.clone()));
            match tried(&done) {
                Ok(new) => {
                    now = new;
                    false
                }
                Err(e) => {
                    done.pop();
                    why = Some(format!("{key} cannot be {value} there: {e}"));
                    true
                }
            }
        });
        if left.is_empty() || left.len() == before {
            return match why {
                Some(why) if from == to => Err(why),
                _ => Ok(done),
            };
        }
    }
}

fn file() -> Option<PathBuf> {
    crate::theme::settings_file("match_properties.json")
}
fn read(file: &Path) -> Option<Keys> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}
/// As it was left, or as KiCad has it at first.
pub fn kept() -> Keys {
    if cfg!(test) { usual() } else { file().and_then(|f| read(&f)).unwrap_or_else(usual) }
}
pub fn remember(on: &Keys) -> Result<(), String> {
    write(on, &file().ok_or("There is no settings folder")?)
}
fn write(on: &Keys, file: &Path) -> Result<(), String> {
    let shown = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    std::fs::create_dir_all(file.parent().unwrap_or(Path::new("."))).map_err(|e| shown(&e))?;
    std::fs::write(file, serde_json::to_vec_pretty(on).map_err(|e| shown(&e))?).map_err(|e| shown(&e))
}

#[cfg(test)]
#[path = "match_properties_tests.rs"]
mod tests;
