//! Convert the wizard protocol's FootprintInstance to a library footprint.
use crate::editors::{
    library::uuid,
    sexpr::{Sexpr, atom, list, num, quote},
};
use serde_json::Value as V;

fn number(v: &V) -> Result<f64, String> {
    if v.is_null() {
        return Ok(0.);
    }
    v.as_f64()
        .or_else(|| v.as_str()?.parse().ok())
        .filter(|n| n.is_finite())
        .ok_or_else(|| format!("Invalid wizard number {v}"))
}
fn mm(v: &V) -> Result<f64, String> {
    Ok(number(v)? / 1e6)
}
fn xy(v: &V) -> Result<[Sexpr; 2], String> {
    Ok([num(mm(&v["x_nm"])?), num(mm(&v["y_nm"])?)])
}
fn at(v: &V, angle: &V) -> Result<Sexpr, String> {
    let [x, y] = xy(v)?;
    Ok(list("at", [x, y, num(number(angle)?)]))
}
fn layer(v: &V) -> Result<Sexpr, String> {
    let name = v
        .as_str()
        .and_then(|s| s.strip_prefix("BL_"))
        .ok_or("Wizard item has no layer")?;
    Ok(quote(&match name {
        "F_SilkS" | "B_SilkS" => name.replace("_SilkS", ".SilkS"),
        "F_CrtYd" | "B_CrtYd" => name.replace("_CrtYd", ".CrtYd"),
        _ => name.replacen('_', ".", 1),
    }))
}
fn uid() -> Sexpr {
    list("uuid", [uuid()])
}
fn text(v: &V, property: Option<&str>) -> Result<Sexpr, String> {
    let t = &v["text"];
    let attrs = &t["attributes"];
    let mut fields = vec![
        quote(t["text"].as_str().unwrap_or("")),
        at(&t["position"], &attrs["angle"]["value_degrees"])?,
        list("layer", [layer(&v["layer"])?]),
        uid(),
    ];
    let mut font = vec![];
    if attrs["size"].is_object() {
        font.push(list("size", xy(&attrs["size"])?))
    }
    if attrs["stroke_width"].is_object() {
        font.push(list(
            "thickness",
            [num(mm(&attrs["stroke_width"]["value_nm"])?)],
        ))
    }
    if !font.is_empty() {
        fields.push(list("effects", [list("font", font)]))
    }
    fields.insert(0, property.map(quote).unwrap_or_else(|| atom("user")));
    Ok(list(
        if property.is_some() {
            "property"
        } else {
            "fp_text"
        },
        fields,
    ))
}
fn outline(poly: &V) -> Result<Sexpr, String> {
    let mut pts = vec![];
    for n in poly["nodes"].as_array().ok_or("Missing polygon nodes")? {
        if let Some(point) = n.get("point") {
            pts.push(list("xy", xy(point)?))
        } else if let Some(arc) = n.get("arc") {
            pts.push(list(
                "arc",
                [
                    list("start", xy(&arc["start"])?),
                    list("mid", xy(&arc["mid"])?),
                    list("end", xy(&arc["end"])?),
                ],
            ));
        } else {
            return Err("Invalid wizard polygon node".into());
        }
    }
    Ok(list("pts", pts))
}
fn model(item: &V) -> Result<Sexpr, String> {
    let mut fields = vec![quote(
        item["filename"].as_str().ok_or("Missing model path")?,
    )];
    if item["visible"] != true {
        fields.push(list("hide", [atom("yes")]))
    }
    fields.push(list("opacity", [num(number(&item["opacity"])?)]));
    // KiCad PackVector3D copies the values verbatim, even for scale and rotation.
    for (src, dest) in [
        ("offset", "offset"),
        ("scale", "scale"),
        ("rotation", "rotate"),
    ] {
        let v = &item[src];
        let xyz = ["x_nm", "y_nm", "z_nm"]
            .iter()
            .map(|key| number(&v[*key]).map(num))
            .collect::<Result<Vec<_>, _>>()?;
        fields.push(list(dest, [list("xyz", xyz)]));
    }
    Ok(list("model", fields))
}
fn zone(item: &V) -> Result<Sexpr, String> {
    let layers = item["layers"]
        .as_array()
        .ok_or("Missing zone layers")?
        .iter()
        .map(layer)
        .collect::<Result<Vec<_>, _>>()?;
    let mut fields = vec![
        list(if layers.len() == 1 { "layer" } else { "layers" }, layers),
        uid(),
    ];
    if let Some(name) = item["name"].as_str() {
        fields.push(list("name", [quote(name)]))
    }
    let border = &item["border"];
    let style = match border["style"].as_str() {
        Some("ZBS_DIAGONAL_FULL") => "full",
        Some("ZBS_DIAGONAL_EDGE") => "edge",
        _ => "none",
    };
    fields.push(list(
        "hatch",
        [atom(style), num(mm(&border["pitch"]["value_nm"])?)],
    ));
    if let Some(priority) = item["priority"].as_u64() {
        fields.push(list("priority", [num(priority as f64)]))
    }
    if let Some(rule) = item.get("rule_area_settings") {
        let flags = ["tracks", "vias", "pads", "copper", "footprints"]
            .into_iter()
            .map(|name| {
                let blocked = rule[format!("keepout_{name}")] == true;
                list(
                    if name == "copper" { "copperpour" } else { name },
                    [atom(if blocked { "not_allowed" } else { "allowed" })],
                )
            });
        fields.push(list("keepout", flags));
    } else if let Some(c) = item.get("copper_settings") {
        fields.push(list(
            "connect_pads",
            [list("clearance", [num(mm(&c["clearance"]["value_nm"])?)])],
        ));
        if let Some(thickness) = c.get("min_thickness") {
            fields.push(list("min_thickness", [num(mm(&thickness["value_nm"])?)]))
        }
    }
    for poly in item["outline"]["polygons"]
        .as_array()
        .ok_or("Missing zone outline")?
    {
        fields.push(list("polygon", [outline(&poly["outline"])?]));
        for hole in poly["holes"].as_array().into_iter().flatten() {
            fields.push(list("polygon", [outline(hole)?]))
        }
    }
    Ok(list("zone", fields))
}
fn graphic(v: &V) -> Result<Sexpr, String> {
    drawing(v, false)
}
fn drawing(v: &V, primitive: bool) -> Result<Sexpr, String> {
    let s = &v["shape"];
    let mut fields = vec![];
    let mut name = "";
    for (key, kind, a, b) in [
        ("segment", "fp_line", "start", "end"),
        ("rectangle", "fp_rect", "top_left", "bottom_right"),
        ("arc", "fp_arc", "start", "end"),
        ("circle", "fp_circle", "center", "radius_point"),
    ] {
        let shape = &s[key];
        if !shape.is_object() {
            continue;
        }
        name = kind;
        fields.push(list(
            if key == "circle" { "center" } else { "start" },
            xy(&shape[a])?,
        ));
        if key == "arc" {
            fields.push(list("mid", xy(&shape["mid"])?))
        }
        if !shape[b].is_object() {
            return Err(format!("Missing {key} {b}"));
        }
        fields.push(list("end", xy(&shape[b])?));
        if key == "circle" || key == "rectangle" {
            let solid = matches!(
                s["attributes"]["fill"]["fill_type"].as_str(),
                Some(
                    "GFT_FILLED"
                        | "GFT_FILLED_WITH_COLOR"
                        | "GFT_FILLED_WITH_BACKGROUND_BODY_COLOR"
                )
            );
            fields.push(list("fill", [atom(if solid { "yes" } else { "no" })]));
        }
        break;
    }
    if let Some(polys) = s["polygon"]["polygons"].as_array() {
        if polys.len() != 1 || polys[0]["holes"].as_array().is_some_and(|h| !h.is_empty()) {
            return Err("Expected a single wizard outline without holes".into());
        }
        name = "fp_poly";
        fields.push(outline(&polys[0]["outline"])?);
        let filled = s["attributes"]["fill"]["fill_type"]
            .as_str()
            .is_some_and(|v| v.starts_with("GFT_FILLED"));
        fields.push(list("fill", [atom(if filled { "yes" } else { "no" })]));
    }
    if let Some(curve) = s.get("bezier") {
        name = "fp_curve";
        let pts = ["start", "control1", "control2", "end"]
            .iter()
            .map(|key| xy(&curve[*key]).map(|p| list("xy", p)))
            .collect::<Result<Vec<_>, _>>()?;
        fields.push(list("pts", pts));
    }
    if name.is_empty() {
        return Err("Unrecognized wizard graphic".into());
    }
    let width = mm(&s["attributes"]["stroke"]["width"]["value_nm"])?;
    if primitive {
        fields.push(list("width", [num(width)]));
        return Ok(list(&name.replacen("fp_", "gr_", 1), fields));
    }
    fields.extend([
        list(
            "stroke",
            [list("width", [num(width)]), list("type", [atom("solid")])],
        ),
        list("layer", [layer(&v["layer"])?]),
        uid(),
    ]);
    Ok(list(name, fields))
}
fn copper_shape(c: &V) -> Result<&'static str, String> {
    Ok(match c["shape"].as_str() {
        Some("PSS_OVAL") => "oval",
        Some("PSS_RECTANGLE" | "PSS_RECT") => "rect",
        Some("PSS_CIRCLE") => "circle",
        Some("PSS_ROUNDRECT" | "PSS_ROUNDED_RECTANGLE" | "PSS_CHAMFEREDRECT") => "roundrect",
        Some("PSS_TRAPEZOID") => "trapezoid",
        Some("PSS_CUSTOM") => "custom",
        _ => return Err(format!("Unknown pad shape {}", c["shape"])),
    })
}
fn copper_fields(c: &V, front: bool) -> Result<Vec<Sexpr>, String> {
    let mut fields = vec![list("size", xy(&c["size"])?)];
    if !front && c["offset"].is_object() {
        fields.push(list("offset", xy(&c["offset"])?))
    }
    match copper_shape(c)? {
        "roundrect" => {
            fields.push(list(
                "roundrect_rratio",
                [num(number(&c["corner_rounding_ratio"])?)],
            ));
            if c["shape"] == "PSS_CHAMFEREDRECT" {
                fields.push(list("chamfer_ratio", [num(number(&c["chamfer_ratio"])?)]));
                fields.push(list(
                    "chamfer",
                    ["top_left", "top_right", "bottom_left", "bottom_right"]
                        .into_iter()
                        .filter(|k| c["chamfered_corners"][*k] == true)
                        .map(atom),
                ));
            }
        }
        "trapezoid" => fields.push(list("rect_delta", xy(&c["trapezoid_delta"])?)),
        "custom" => {
            let anchor = match c["custom_anchor_shape"].as_str() {
                Some("PSS_RECTANGLE") => "rect",
                Some("PSS_CIRCLE") | None => "circle",
                _ => return Err("Unknown custom pad anchor".into()),
            };
            fields.push(list(
                "options",
                [
                    list("clearance", [atom("outline")]),
                    list("anchor", [atom(anchor)]),
                ],
            ));
            let primitives = c["custom_shapes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| drawing(item, true))
                .collect::<Result<Vec<_>, _>>()?;
            fields.push(list("primitives", primitives));
        }
        _ => {}
    }
    Ok(fields)
}
fn pad(v: &V) -> Result<Sexpr, String> {
    let stack = &v["pad_stack"];
    let copper = stack["copper_layers"].as_array().ok_or("No pad copper")?;
    let mode = match stack["type"].as_str() {
        Some("PST_FRONT_INNER_BACK") => "front_inner_back",
        Some("PST_CUSTOM") => "custom",
        Some("PST_NORMAL") | None if copper.len() == 1 => "",
        _ => return Err("Invalid wizard pad stack type or layer count".into()),
    };
    let front = if mode.is_empty() {
        0
    } else {
        copper
            .iter()
            .position(|c| c["layer"] == "BL_F_Cu")
            .ok_or("Missing front pad geometry")?
    };
    let c = &copper[front];
    let shape = copper_shape(c)?;
    let kind = match v["type"].as_str() {
        Some("PT_SMD") => "smd",
        Some("PT_PTH") => "thru_hole",
        Some("PT_NPTH") => "np_thru_hole",
        Some("PT_EDGE_CONNECTOR") => "connect",
        _ => return Err(format!("Unknown wizard pad type {}", v["type"])),
    };
    let layers = stack["layers"]
        .as_array()
        .ok_or("Missing wizard pad layers")?
        .iter()
        .map(layer)
        .collect::<Result<Vec<_>, _>>()?;
    let mut fields = vec![
        quote(v["number"].as_str().unwrap_or("")),
        atom(kind),
        atom(shape),
        at(&v["position"], &stack["angle"]["value_degrees"])?,
    ];
    fields.extend(copper_fields(c, true)?);
    fields.push(list("layers", layers));
    let mut drill = vec![];
    if kind.ends_with("hole") {
        let size = &stack["drill"]["diameter"];
        let (x, y) = (mm(&size["x_nm"])?, mm(&size["y_nm"])?);
        if x <= 0. || y <= 0. {
            return Err("Missing wizard pad drill size".into());
        }
        if x == y {
            drill.push(num(x))
        } else {
            drill.extend([atom("oval"), num(x), num(y)])
        }
    }
    if c["offset"].is_object() {
        drill.push(list("offset", xy(&c["offset"])?))
    }
    if !drill.is_empty() {
        fields.push(list("drill", drill))
    }
    if !mode.is_empty() {
        let mut layers = vec![list("mode", [atom(mode)])];
        let mut seen = std::collections::HashSet::from(["F.Cu".to_string()]);
        for (index, entry) in copper.iter().enumerate() {
            if index == front {
                continue;
            }
            let name = if mode == "front_inner_back" && entry["layer"] == "BL_In1_Cu" {
                quote("Inner")
            } else {
                layer(&entry["layer"])?
            };
            if !seen.insert(name.text()) {
                return Err("Duplicate wizard pad layer".into());
            }
            let mut items = vec![name, list("shape", [atom(copper_shape(entry)?)])];
            items.extend(copper_fields(entry, false)?);
            layers.push(list("layer", items));
        }
        fields.push(list("padstack", layers));
    }
    fields.push(uid());
    Ok(list("pad", fields))
}
pub(super) fn convert(mut reply: V) -> Result<Sexpr, String> {
    if reply["status"] != "WGS_OK" && reply["status"] != 1 {
        return Err(reply["error_message"]
            .as_str()
            .or(reply["errorMessage"].as_str())
            .unwrap_or("Footprint generation failed")
            .to_string());
    }
    // Accept both JSON spellings allowed by protobuf.
    fn normalize(v: &mut V) {
        if let Some(items) = v.as_array_mut() {
            for item in items {
                normalize(item)
            }
        }
        if let Some(obj) = v.as_object_mut() {
            for (k, mut field) in std::mem::take(obj) {
                normalize(&mut field);
                let mut key = String::new();
                for c in k.chars() {
                    if c.is_ascii_uppercase() {
                        key.push('_')
                    }
                    key.push(c.to_ascii_lowercase())
                }
                obj.insert(key, field);
            }
        }
    }
    normalize(&mut reply);
    let fp = &reply["content"];
    if !fp["@type"]
        .as_str()
        .is_some_and(|s| s.ends_with("/kiapi.board.types.FootprintInstance"))
    {
        return Err("Wizard did not return a footprint".into());
    }
    let def = &fp["definition"];
    let name = def["id"]["entry_name"]
        .as_str()
        .filter(|s| {
            !s.is_empty() && !s.contains(['/', '\\', ':']) && !s.chars().any(char::is_control)
        })
        .ok_or("Invalid generated footprint name")?;
    let mut fields = vec![
        quote(name),
        list("version", [atom("20260206")]),
        list("generator", [quote("Backplane-eCAD")]),
        list("layer", [quote("F.Cu")]),
    ];
    for (key, label) in [
        ("reference_field", "Reference"),
        ("value_field", "Value"),
        ("datasheet_field", "Datasheet"),
        ("description_field", "Description"),
    ] {
        let field = fp.get(key).unwrap_or(&def[key]);
        if field["text"].is_object() {
            fields.push(text(&field["text"], Some(label))?)
        }
    }
    for item in def["items"]
        .as_array()
        .ok_or("Missing footprint geometry")?
    {
        fields.push(
            match item["@type"]
                .as_str()
                .unwrap_or("")
                .rsplit('.')
                .next()
                .unwrap_or("")
            {
                "Pad" => pad(item)?,
                "Zone" => zone(item)?,
                "Footprint3DModel" => model(item)?,
                "Field" => text(
                    &item["text"],
                    Some(item["name"].as_str().ok_or("Missing field name")?),
                )?,
                "BoardGraphicShape" => graphic(item)?,
                "BoardText" => text(item, None)?,
                other => return Err(format!("Cannot convert wizard item {other}")),
            },
        );
    }
    Ok(list("footprint", fields))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn wizard_layer_stack_roundtrip() {
        let fp=convert(json!({"status":"WGS_OK","content":{
            "@type":"type.googleapis.com/kiapi.board.types.FootprintInstance",
            "definition":{"id":{"entryName":"LayerStack"},"items":[{
                "@type":"type.googleapis.com/kiapi.board.types.Pad",
                "number":"1","type":"PT_PTH","position":{},
                "padStack":{"type":"PST_FRONT_INNER_BACK","layers":["BL_F_Cu","BL_In1_Cu","BL_B_Cu","BL_F_Mask","BL_B_Mask"],
                "drill":{"diameter":{"xNm":500000,"yNm":500000}},
                "copperLayers":[
                {"layer":"BL_B_Cu","shape":"PSS_CUSTOM","size":{"xNm":1100000,"yNm":1100000},"customAnchorShape":"PSS_CIRCLE",
                 "customShapes":[{"shape":{"segment":{"start":{},"end":{"xNm":1100000}},"attributes":{"stroke":{"width":{"valueNm":400000}}}}}]},
                {"layer":"BL_F_Cu","shape":"PSS_CIRCLE","size":{"xNm":1500000,"yNm":1500000}},
                {"layer":"BL_In1_Cu","shape":"PSS_ROUNDRECT","size":{"xNm":1400000,"yNm":1200000},"cornerRoundingRatio":0.2,"offset":{"xNm":50000}}
                ]}
            }]}
        }})).unwrap();
        let check = |fp: &Sexpr| {
            let pad = fp.get("pad").unwrap();
            assert_eq!(pad.arg(2), "circle");
            assert_eq!(pad.xy("size"), Some([1.5, 1.5]));
            let stack = pad.get("padstack").unwrap();
            let inner = stack.all("layer").find(|l| l.arg(0) == "Inner").unwrap();
            assert_eq!(inner.xy("offset"), Some([0.05, 0.]));
            assert_eq!(inner.get("roundrect_rratio").unwrap().num(0), Some(0.2));
            let back = stack.all("layer").find(|l| l.arg(0) == "B.Cu").unwrap();
            let line = back.at(&["primitives", "gr_line"]).unwrap();
            assert_eq!(line.xy("end"), Some([1.1, 0.]));
            assert_eq!(line.get("width").unwrap().num(0), Some(0.4));
        };
        check(&fp);
        if let Some(cli) = std::env::var_os("KICAD_ORACLE_CLI") {
            let dir = tempfile::tempdir().unwrap();
            let src = dir.path().join("Test.pretty");
            let out = dir.path().join("Output.pretty");
            std::fs::create_dir(&src).unwrap();
            let file = "LayerStack.kicad_mod";
            let session = super::super::Session {
                plugin: super::super::Installed {
                    title: String::new(),
                    entry: Default::default(),
                    python: false,
                    args: vec![],
                },
                params: vec![],
                name: fp.arg(0),
                text: fp.to_file(),
            };
            session.export(src.join(file)).unwrap();
            let result = std::process::Command::new(cli)
                .args(["fp", "upgrade", "--force", "-o"])
                .arg(&out)
                .arg(&src)
                .output()
                .unwrap();
            assert!(result.status.success(), "{result:?}");
            let reread =
                std::fs::read_to_string(out.join(file)).expect("KiCad did not export LayerStack");
            let doc = super::super::LibDoc::from_text(&out.join(file), &reread).unwrap();
            check(doc.cell(doc.parts()[0].0).unwrap());
        }
    }

    #[test]
    #[ignore = "requires Python and KICAD_ORACLE_CLI"]
    fn wizard_mixed_geometry() {
        use super::super::{LibDoc, Session, api_plugins};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/wizard");
        let plugin = api_plugins::discover(vec![root], "footprint_wizard")
            .remove("api.plugin.org.example.geometry.generate")
            .unwrap();
        let w = Session::start(plugin).unwrap().generate().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("Input.pretty");
        let out = dir.path().join("Output.pretty");
        std::fs::create_dir(&src).unwrap();
        let name = "Geometry.kicad_mod";
        w.export(src.join(name)).unwrap();
        let cli = std::env::var_os("KICAD_ORACLE_CLI").unwrap();
        let result = std::process::Command::new(cli)
            .args(["fp", "upgrade", "--force", "-o"])
            .arg(&out)
            .arg(&src)
            .output()
            .unwrap();
        assert!(result.status.success(), "{result:?}");
        for file in [src.join(name), out.join(name)] {
            let doc = LibDoc::open(&file).unwrap_or_else(|e| panic!("{e}: {result:?}"));
            let fp = doc.cell(doc.parts()[0].0).unwrap();
            eprintln!("{}", fp.compact());
            assert_eq!(fp.get("fp_arc").unwrap().xy("mid"), Some([3., 1.]));
            assert_eq!(fp.get("fp_circle").unwrap().xy("center"), Some([-3., 0.]));
            assert_eq!(fp.at(&["fp_poly", "pts"]).unwrap().all("xy").count(), 4);
            assert_eq!(fp.at(&["fp_text", "at"]).unwrap().num(2), Some(45.));
            let stack = fp.at(&["pad", "padstack"]).unwrap();
            let back = stack.all("layer").find(|l| l.arg(0) == "B.Cu").unwrap();
            assert_eq!(
                back.at(&["primitives", "gr_poly", "pts"])
                    .unwrap()
                    .all("xy")
                    .count(),
                4
            );
            assert_eq!(
                fp.at(&["zone", "keepout", "tracks"]).unwrap().arg(0),
                "not_allowed"
            );
            assert_eq!(
                fp.at(&["zone", "keepout", "pads"]).unwrap().arg(0),
                "allowed"
            );
            assert_eq!(
                fp.at(&["zone", "polygon", "pts"])
                    .unwrap()
                    .all("xy")
                    .count(),
                4
            );
            let model = fp.get("model").unwrap();
            assert_eq!(model.arg(0), "fixture.step");
            assert_eq!(model.at(&["offset", "xyz"]).unwrap().num(0), Some(0.25));
            assert_eq!(model.at(&["rotate", "xyz"]).unwrap().num(2), Some(90.));
            assert_eq!(model.at(&["scale", "xyz"]).unwrap().num(1), Some(2.));
            assert_eq!(model.get("opacity").unwrap().num(0), Some(0.75));
        }
    }
}
