//! Board and schematic attachments. The native codec also reads older KiCad checksums.
use super::*;
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde_json::json;
use std::io::Write as _;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Operation {
    Add,
    Extract,
    Remove,
}

pub(super) fn attachment(name: &str, bytes: &[u8]) -> Result<Sexpr, String> {
    if bytes.len() > 268435456 {
        return Err("The attachment exceeds the 256 MiB decoder limit".into());
    }
    let kind = match Path::new(name)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "step" | "stp" | "stpz" | "wrl" | "wrz" => "model",
        "woff" | "woff2" | "ttf" | "otf" => "font",
        "pdf" => "datasheet",
        "kicad_wks" => "worksheet",
        _ => "other",
    };
    let reply = crate::engine::ask(
        "EncodeEmbedded",
        &json!({"base64": STANDARD.encode(bytes), "checksum": ""}),
    )?;
    let data = reply["base64"].as_str().ok_or("Missing encoded data")?;
    let checksum = reply["checksum"].as_str().ok_or("Missing checksum")?;
    Ok(list(
        "file",
        [
            list("name", [quote(name)]),
            list("type", [atom(kind)]),
            list("data", [atom(&format!("|{data}|"))]),
            list("checksum", [quote(checksum)]),
        ],
    ))
}

pub(super) fn unpack(file: &Sexpr) -> Result<Vec<u8>, String> {
    let mut data = String::new();
    for part in file
        .get("data")
        .ok_or("Missing embedded data")?
        .items()
        .iter()
        .skip(1)
    {
        data.extend(
            part.text()
                .chars()
                .filter(|c| *c != '|' && !c.is_whitespace()),
        );
    }
    let checksum = file.get("checksum").ok_or("Missing checksum")?.arg(0);
    let reply = crate::engine::ask(
        "DecodeEmbedded",
        &json!({"base64":data, "checksum":checksum}),
    )
    .map_err(|_| "The embedded data or its checksum is invalid")?;
    STANDARD
        .decode(reply.as_str().ok_or("Missing decoded data")?)
        .map_err(|e| e.to_string())
}

fn filename(file: &Sexpr) -> String {
    file.get("name").map(|n| n.arg(0)).unwrap_or_default()
}

fn insert(files: &mut Sexpr, file: Sexpr) -> Result<(), String> {
    let name = filename(&file);
    if name.is_empty() || files.all("file").any(|f| filename(f) == name) {
        return Err(format!("An attachment named {name} already exists"));
    }
    files.items_mut().push(file);
    Ok(())
}

fn extract(path: &Path, file: &Sexpr) -> Result<(), String> {
    let bytes = unpack(file)?;
    let mut output =
        std::fs::File::create_new(path).map_err(|e| format!("{} — {e}", path.display()))?;
    if let Err(e) = output.write_all(&bytes) {
        drop(output);
        let _ = std::fs::remove_file(path);
        return Err(e.to_string());
    }
    Ok(())
}

impl KicadBloodPane {
    pub(super) fn embedded_file(
        &mut self,
        op: Operation,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let sheet = self.sheet()?;
        let path = sheet.doc.path().to_owned();
        let mark = sheet.doc.mark();
        let mut files = match sheet.doc.section("embedded_files") {
            Ok(section) => section,
            Err(_) => sexpr::parse(&sheet.doc.text()?)
                .map_err(|e| e.to_string())?
                .get("embedded_files")
                .cloned()
                .unwrap_or_else(|| list("embedded_files", [])),
        };
        let apply = move |this: &mut Self, files: Sexpr, label: &str| -> Result<(), String> {
            let sheet = this.sheet()?;
            let _turn = sheet.doc.turn()?;
            if sheet.doc.mark() != mark || sheet.doc.path() != path {
                return Err("The document changed. Choose the attachment again.".into());
            }
            sheet.doc.put_sections(label, &[files])?;
            sheet.refresh()
        };
        if op == Operation::Add {
            let chooser = cx.prompt_for_paths(PathPromptOptions {
                files: true,
                directories: false,
                multiple: true,
                prompt: Some("Embed".into()),
            });
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = chooser.await else {
                    return;
                };
                if paths.is_empty() {
                    return;
                }
                let result = cx
                    .background_executor()
                    .spawn(async move {
                        for source in paths {
                            let name = source
                                .file_name()
                                .and_then(|n| n.to_str())
                                .ok_or("Invalid file name")?;
                            let bytes = std::fs::read(&source)
                                .map_err(|e| format!("{} — {e}", source.display()))?;
                            insert(&mut files, attachment(name, &bytes)?)?;
                        }
                        Ok::<_, String>(files)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let result = result.and_then(|f| apply(this, f, "Embed files"));
                    this.say(result);
                    cx.notify();
                });
            })
            .detach();
            return Ok(());
        }
        let names: Vec<_> = files.all("file").map(filename).collect();
        if names.is_empty() {
            return Err("This document has no embedded files".into());
        }
        let mut buttons: Vec<_> = names.iter().map(String::as_str).collect();
        buttons.push("Cancel");
        let remove = op == Operation::Remove;
        let choice = window.prompt(
            if remove {
                gpui::PromptLevel::Warning
            } else {
                gpui::PromptLevel::Info
            },
            if remove {
                "Which embedded file should be removed?"
            } else {
                "Which file should be extracted?"
            },
            None,
            &buttons,
            cx,
        );
        let dir = sheet
            .doc
            .path()
            .parent()
            .unwrap_or(Path::new("."))
            .to_owned();
        cx.spawn(async move |this, cx| {
            let Ok(index) = choice.await else { return };
            let Some(name) = names.get(index) else { return };
            let result = if remove {
                let Some(pos) = files
                    .items()
                    .iter()
                    .position(|f| f.key() == "file" && filename(f) == *name)
                else {
                    return;
                };
                files.items_mut().remove(pos);
                let _ = this.update(cx, |this, cx| {
                    let result = apply(this, files, "Remove embedded file");
                    this.say(result);
                    cx.notify();
                });
                return;
            } else {
                let safe = name
                    .rsplit(['/', '\\'])
                    .next()
                    .filter(|s| !matches!(*s, "" | "." | ".."))
                    .unwrap_or("attachment");
                let Ok(chooser) = this.update(cx, |_, cx| cx.prompt_for_new_path(&dir, Some(safe)))
                else {
                    return;
                };
                let Ok(Ok(Some(dest))) = chooser.await else {
                    return;
                };
                cx.background_executor()
                    .spawn(async move {
                        extract(&dest, files.all("file").nth(index).ok_or("Missing file")?)
                    })
                    .await
            };
            let _ = this.update(cx, |this, cx| {
                this.say(result);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn embedded_file_duplicate_does_not_replace_the_original() {
        let mut files =
            sexpr::parse(r#"(embedded_files (file (name "a.pdf") (type datasheet)))"#).unwrap();
        let before = files.clone();
        assert!(insert(&mut files, before.get("file").unwrap().clone()).is_err());
        assert_eq!(files, before);
    }

    #[test]
    #[ignore = "requires the native attachment codec"]
    fn embedded_file_binary_roundtrip_and_corruption() {
        let bytes: Vec<u8> = (0..=255).cycle().take(131075).collect();
        let mut file = attachment("part.STEP", &bytes).unwrap();
        assert_eq!(file.get("type").unwrap().arg(0), "model");
        assert_eq!(
            unpack(&sexpr::parse(&file.compact()).unwrap()).unwrap(),
            bytes
        );
        file.set(list("checksum", [quote("bad")]));
        assert!(unpack(&file).is_err());
    }

    #[test]
    #[ignore = "requires the native attachment codec and editable sections"]
    fn embedded_file_undo_preserves_the_exact_document() {
        let stem = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../examples/multiboard_sample/carrier/carrier");
        for ext in ["kicad_pcb", "kicad_sch"] {
            let mut doc = crate::engine::Document::open(&stem.with_extension(ext)).unwrap();
            let before = doc.text().unwrap();
            let section = list(
                "embedded_files",
                [attachment("binary.dat", &[0, 255, 17]).unwrap()],
            );
            doc.put_sections("Embed files", &[section]).unwrap();
            let text = doc.text().unwrap();
            let root = sexpr::parse(&text).unwrap();
            assert_eq!(root.all("embedded_files").count(), 1);
            assert_eq!(
                unpack(root.at(&["embedded_files", "file"]).unwrap()).unwrap(),
                [0, 255, 17]
            );
            doc.undo().unwrap();
            assert_eq!(doc.text().unwrap(), before);
        }
    }

    /// KiCad 9 opens no file with a line of more than a million bytes, KiCad 10 none of more than 16 million.
    /// With `KICAD_TEST_OUT` the files are left there. `KICAD_TEST_SIZE` is that of the attachment.
    #[test]
    #[ignore = "requires the native attachment codec and editable sections"]
    fn a_large_attachment_has_short_lines() {
        let keep = std::env::var_os("KICAD_TEST_OUT").map(std::path::PathBuf::from);
        let folder = keep.clone().unwrap_or_else(|| std::env::temp_dir().join(format!("kb-attach-{}", std::process::id())));
        std::fs::create_dir_all(&folder).unwrap();
        let size: usize = std::env::var("KICAD_TEST_SIZE").map_or(1_200_000, |s| s.parse().unwrap());
        // Noise, which does not pack.
        let mut state = 88172645463325252u64;
        let bytes: Vec<u8> = (0..size).map(|_| { state ^= state << 13; state ^= state >> 7; state ^= state << 17; (state >> 32) as u8 }).collect();
        let files = list("embedded_files", [attachment("noise.pdf", &bytes).unwrap()]);
        let check = |text: &str, root: &Sexpr, holder: &[&str]| {
            assert!(text.len() > size && text.lines().all(|l| l.len() < 1000));
            assert!(unpack(root.at(holder).unwrap()).unwrap() == bytes, "{holder:?}");
        };
        for (name, text) in [
            ("board.kicad_pcb", r#"(kicad_pcb (version 20241229) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (25 "Edge.Cuts" user)) (setup (pad_to_mask_clearance 0)) (net 0 ""))"#),
            ("sheet.kicad_sch", r#"(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid "11111111-0000-4000-8000-000000000001") (paper "A4") (lib_symbols) (sheet_instances (path "/" (page "1"))) (embedded_fonts no))"#),
        ] {
            let file = folder.join(format!("{size}-{name}"));
            std::fs::write(&file, text).unwrap();
            let mut doc = crate::engine::Document::open(&file).unwrap();
            doc.put_sections("Embed files", &[files.clone()]).unwrap();
            doc.save().unwrap();
            let text = std::fs::read_to_string(&file).unwrap();
            check(&text, &sexpr::parse(&text).unwrap(), &["embedded_files", "file"]);
            doc.undo().unwrap();
            assert!(!doc.text().unwrap().contains("noise.pdf"));
        }
        for (name, text, holder) in [
            ("part.kicad_mod", r#"(footprint "part" (version 20241229) (generator "pcbnew") (layer "F.Cu") (attr smd))"#, vec!["embedded_files", "file"]),
            ("parts.kicad_sym", r#"(kicad_symbol_lib (version 20241209) (generator "x") (generator_version "9.0") (symbol "S" (exclude_from_sim no) (in_bom yes) (on_board yes) (property "Reference" "U" (at 0 0 0) (effects (font (size 1.27 1.27))))))"#, vec!["symbol", "embedded_files", "file"]),
        ] {
            let mut root = sexpr::parse(text).unwrap();
            match root.get_mut("symbol") {
                Some(symbol) => symbol.items_mut().push(files.clone()),
                None => root.items_mut().push(files.clone()),
            }
            let text = root.to_file();
            std::fs::write(folder.join(format!("{size}-{name}")), &text).unwrap();
            check(&text, &sexpr::parse(&text).unwrap(), &holder);
        }
        if keep.is_none() {
            std::fs::remove_dir_all(&folder).unwrap();
        }
    }
}
