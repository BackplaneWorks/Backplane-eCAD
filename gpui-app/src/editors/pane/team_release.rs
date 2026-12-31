//! Publication uses an immutable snapshot so the manifest always describes
//! exactly what the backend reads, even during a subsequent library save.
use super::*;
use sha2::{Digest, Sha256};

fn digest(node: &Sexpr) -> String {
    // The compact S-expression encoding differs from KiCad's STRING_FORMATTER.
    // Its digest must not be marked as KiCad v1.
    format!("ecad-v1:{:x}", Sha256::digest(node.compact().as_bytes()))
}
fn member(text: &str, name: &str) -> Result<Sexpr, String> {
    let tree = sexpr::parse(text).map_err(|e| e.to_string())?;
    match tree.key() {
        "footprint" if tree.arg(0) == name => Ok(tree),
        "kicad_symbol_lib" => {
            let mut matches = tree.all("symbol").filter(|s| s.arg(0) == name);
            let symbol = matches.next().ok_or("Symbol no longer present")?;
            if matches.next().is_some() {
                return Err("Duplicate symbol name".into());
            }
            if symbol.get("extends").is_some() {
                return Err("The Git workspace cannot release derived symbols".into());
            }
            Ok(symbol.clone())
        }
        _ => Err("Expected the selected symbol or footprint".into()),
    }
}
fn digests(mut node: Sexpr) -> (String, String) {
    let whole = digest(&node);
    if node.key() == "symbol" {
        node.items_mut()
            .retain(|n| n.key() != "property" || !n.arg(0).eq_ignore_ascii_case("Lifecycle"));
    } else {
        node.items_mut().retain(|n| {
            matches!(
                n.key(),
                "" | "attr"
                    | "pad"
                    | "zone"
                    | "net_tie_pad_groups"
                    | "allow_soldermask_bridges"
                    | "fp_line"
                    | "fp_rect"
                    | "fp_circle"
                    | "fp_arc"
                    | "fp_poly"
                    | "fp_curve"
                    | "barcode"
                    | "stackup"
            )
        });
        for item in node.items_mut() {
            if !item.key().is_empty() {
                item.items_mut().retain(|f| {
                    !matches!(
                        f.key(),
                        "uuid"
                            | "locked"
                            | "net"
                            | "pinfunction"
                            | "pintype"
                            | "filled_polygon"
                            | "clearance"
                            | "solder_mask_margin"
                            | "solder_paste_margin"
                            | "solder_paste_margin_ratio"
                            | "zone_connect"
                            | "thermal_gap"
                            | "thermal_bridge_width"
                    )
                });
            }
        }
    }
    (digest(&node), whole)
}

pub(super) fn publish(
    src: &Source,
    item: &Msg,
    comment: &str,
    original: &str,
) -> Result<String, String> {
    if comment.trim().is_empty() {
        return Err("Enter a release comment".into());
    }
    let input = PathBuf::from(src.local(item)?);
    let io = |e: std::io::Error| e.to_string();
    let (content, whole) = digests(member(original, &item.text(3))?);
    let folder = tempfile::tempdir().map_err(io)?;
    let upload = folder
        .path()
        .join(input.file_name().ok_or("Missing member filename")?);
    std::fs::write(&upload, original).map_err(io)?;
    let mut client = src.open()?;
    if std::fs::read(&input).map_err(io)? != original.as_bytes() {
        return Err("Library changed since selection. Review the saved part again.".into());
    }
    let request = Msg::new()
        .bytes(1, item.text(1))
        .bytes(2, item.text(6))
        .bytes(3, upload.to_str().ok_or("Invalid upload path")?)
        .bytes(4, content)
        .bytes(5, comment)
        .bytes(7, unique())
        .bytes(8, whole);
    let reply = client.call("ReleaseRevisionRequest", request)?;
    match reply.num(1) {
        1 if !reply.sub(2).text(1).is_empty() => Ok(format!(
            "Released {} — revision {}",
            item.text(3),
            reply.sub(2).text(2)
        )),
        2 => Ok(format!("Release of {} pending approval", item.text(3))),
        _ => Err("The workspace did not confirm publication".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn team_library_release_uses_selected_member() {
        let source = r#"(kicad_symbol_lib (symbol "A" (property "Lifecycle" "Prototype") (pin input line)) (symbol "B"))"#;
        let get = |text: &str| digests(member(text, "A").unwrap());
        let (content, whole) = get(source);
        assert_eq!(
            get(&source.replace("\"B\"", "\"Other\"")),
            (content.clone(), whole.clone())
        );
        let changed = get(&source.replace("Prototype", "Active"));
        assert_eq!(changed.0, content);
        assert_ne!(changed.1, whole);
        assert_ne!(get(&source.replace("input", "output")).0, content);
        assert!(member(source, "Missing").is_err());
    }
}
