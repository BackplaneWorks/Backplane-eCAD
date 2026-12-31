//! 3D model embedding/extraction and 3D assembly commands:
//! `pcbnew.EditorControl.collect3DModels`, `extract3DModels`, `editAssembly`.
use super::bulk::migrate_3d_models;
use super::*;
use crate::editors::lib_tables;
use crate::editors::sexpr::{self, Sexpr, list, quote};
use crate::engine::apply_design_block::ApplyBoardDiff;
use std::io::Write as _;

const EMBED_PREFIX: &str = "kicad-embed://";

fn footprint_uuid(fp: &Sexpr) -> Option<String> {
    let id = fp.get("uuid").or_else(|| fp.get("tstamp")).map(|u| u.arg(0))?;
    (!id.is_empty()).then_some(id)
}

/// Split `filename` into `(stem, dot_ext)` (e.g. `"part.step"` -> `("part", ".step")`).
fn split_filename(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(idx) if idx > 0 => (&name[..idx], &name[idx..]),
        _ => (name, ""),
    }
}

/// Pick a free embedded name not present in `taken`, appending `_2`, `_3`, ... before the extension.
fn unique_embed_name(desired: &str, taken: &HashMap<String, Vec<u8>>) -> String {
    if !taken.contains_key(desired) {
        return desired.to_owned();
    }
    let (stem, ext) = split_filename(desired);
    for n in 2u32.. {
        let candidate = format!("{stem}_{n}{ext}");
        if !taken.contains_key(&candidate) {
            return candidate;
        }
    }
    unreachable!()
}

/// Atomically create a new file in `dir` without overwriting any existing file.
/// If `desired` exists, tries `stem_2.ext`, `stem_3.ext`, ... using `File::create_new`.
/// Returns the actual filename created inside `dir`.
pub(crate) fn write_new_unique(dir: &Path, desired: &str, bytes: &[u8]) -> Result<(String, PathBuf), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let (stem, ext) = split_filename(desired);
    for n in 1u32..10_000 {
        let fname = if n == 1 { desired.to_owned() } else { format!("{stem}_{n}{ext}") };
        let path = dir.join(&fname);
        match std::fs::File::create_new(&path) {
            Ok(mut f) => {
                if let Err(e) = f.write_all(bytes) {
                    drop(f);
                    let _ = std::fs::remove_file(&path);
                    return Err(format!("{}: {e}", path.display()));
                }
                return Ok((fname, path));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    Err(format!("Could not allocate a free filename for '{desired}' in {}", dir.display()))
}

/// Resolve an external 3D model URI using KiCad's path variable resolver
/// (`${KIPRJMOD}`, `${KICAD10_3DMODEL_DIR}`, legacy `${KICAD*_3DMODEL_DIR}`, etc.)
/// plus project/board directory and configured 3D search directories.
pub(crate) fn resolve_external_model_path(
    raw: &str,
    board_dir: &Path,
    search_dirs: &[PathBuf],
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<PathBuf> {
    let expanded = migrate_3d_models::expand_env_str(raw, Some(board_dir), env_lookup);
    let candidate = PathBuf::from(&expanded);
    if candidate.is_absolute() {
        return candidate.is_file().then_some(candidate);
    }
    let in_board = board_dir.join(&candidate);
    if in_board.is_file() {
        return Some(in_board);
    }
    for dir in search_dirs {
        let p = dir.join(&candidate);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

/// Embed external 3D models referenced by `(footprint ... (model "<path>" ...))` into the board's
/// `(embedded_files ...)` section using KiCad's Zstandard+base64+Murmur attachment codec, and
/// rewrite their URIs to `kicad-embed://<name>`.
///
/// Collision safety: compares raw bytes against both already-embedded files and models collected
/// earlier in the same pass. Identical bytes share one embedded name; distinct bytes with the same
/// basename are renamed (`stem_2.ext`, ...) so no model is ever clobbered.
pub(crate) fn collect_3d_models_in_board_with(
    board: &mut Sexpr,
    board_dir: &Path,
    search_dirs: &[PathBuf],
    env_lookup: &dyn Fn(&str) -> Option<String>,
    mut make_attachment: impl FnMut(&str, &[u8]) -> Result<Sexpr, String>,
    mut unpack_file: impl FnMut(&Sexpr) -> Result<Vec<u8>, String>,
) -> Result<(usize, usize, Vec<(String, Sexpr)>), String> {
    // Index already-embedded files by name -> raw bytes so we can detect identical vs colliding names.
    let mut existing_bytes: HashMap<String, Vec<u8>> = HashMap::new();
    if let Some(ef) = board.get("embedded_files") {
        for file in ef.all("file") {
            let name = file.get("name").map(|n| n.arg(0)).unwrap_or_default();
            if !name.is_empty() {
                let bytes = unpack_file(file).unwrap_or_default();
                existing_bytes.insert(name, bytes);
            }
        }
    }

    let mut new_attachments: Vec<(String, Vec<u8>)> = Vec::new();
    let mut changed_footprints: Vec<(String, Sexpr)> = Vec::new();
    let mut embedded = 0usize;
    let mut skipped = 0usize;

    for fp in board.items_mut().iter_mut().filter(|n| n.key() == "footprint") {
        let mut fp_changed = false;
        for model in fp.items_mut().iter_mut().filter(|n| n.key() == "model") {
            let uri = model.arg(0);
            if uri.is_empty() || uri.starts_with(EMBED_PREFIX) {
                continue;
            }
            let Some(full) = resolve_external_model_path(&uri, board_dir, search_dirs, env_lookup) else {
                skipped += 1;
                continue;
            };
            let Ok(bytes) = std::fs::read(&full) else {
                skipped += 1;
                continue;
            };
            let desired = full
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("model.step")
                .to_owned();

            // Reuse an existing entry only when its decoded bytes are identical; otherwise pick a free name.
            let chosen = if let Some((existing_name, _)) =
                existing_bytes.iter().find(|(k, v)| *k == &desired && *v == &bytes)
            {
                existing_name.clone()
            } else if let Some((existing_name, _)) =
                existing_bytes.iter().find(|(_, v)| *v == &bytes)
            {
                existing_name.clone()
            } else {
                let name = unique_embed_name(&desired, &existing_bytes);
                existing_bytes.insert(name.clone(), bytes.clone());
                new_attachments.push((name.clone(), bytes));
                name
            };

            if model.items().len() > 1 {
                model.items_mut()[1] = quote(&format!("{EMBED_PREFIX}{chosen}"));
                fp_changed = true;
            }
            embedded += 1;
        }
        if fp_changed && let Some(id) = footprint_uuid(fp) {
            changed_footprints.push((id, fp.clone()));
        }
    }

    if !new_attachments.is_empty() {
        let mut ef = board
            .get("embedded_files")
            .cloned()
            .unwrap_or_else(|| list("embedded_files", []));
        for (fname, bytes) in new_attachments {
            ef.items_mut().push(make_attachment(&fname, &bytes)?);
        }
        if board.get("embedded_files").is_some() {
            board.set(ef);
        } else {
            board.items_mut().push(ef);
        }
    }
    Ok((embedded, skipped, changed_footprints))
}

/// Embed external 3D models into the board using KiCad's native Zstandard+base64+Murmur codec
/// and KiCad's path variable resolver (`${KICAD10_3DMODEL_DIR}`, `${KIPRJMOD}`, settings vars).
pub(crate) fn collect_3d_models_in_board(
    board: &mut Sexpr,
    board_dir: &Path,
) -> Result<(usize, usize, Vec<(String, Sexpr)>), String> {
    let settings_vars = lib_tables::load_kicad_common_vars();
    let default_3d_dir = migrate_3d_models::default_kicad10_3dmodel_dir();
    let base_lookup = |k: &str| lib_tables::env_with_settings(&settings_vars, k);
    let env_lookup = |k: &str| {
        migrate_3d_models::resolve_3d_env_var(k, default_3d_dir.as_deref(), &base_lookup)
    };
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    if let Some(d) = env_lookup("KICAD10_3DMODEL_DIR") {
        let p = PathBuf::from(d);
        if p.is_dir() {
            search_dirs.push(p);
        }
    }
    collect_3d_models_in_board_with(
        board,
        board_dir,
        &search_dirs,
        &env_lookup,
        super::embedded_files::attachment,
        super::embedded_files::unpack,
    )
}

/// Extract embedded `model` files from `(embedded_files ...)` to `out_dir` without overwriting
/// existing files (`File::create_new` + unique free name), and rewrite `kicad-embed://<name>`
/// URIs in footprints to `${KIPRJMOD}/3dmodels/<written_name>`.
pub(crate) fn extract_3d_models_from_board_with(
    board: &mut Sexpr,
    out_dir: &Path,
    mut unpack_file: impl FnMut(&Sexpr) -> Result<Vec<u8>, String>,
) -> Result<(usize, Vec<(String, Sexpr)>), String> {
    let Some(ef) = board.get("embedded_files").cloned() else {
        return Ok((0, Vec::new()));
    };
    let mut extracted_map: HashMap<String, String> = HashMap::new();
    for file in ef.all("file") {
        let is_model = file.get("type").is_some_and(|t| t.arg(0) == "model");
        if !is_model {
            continue;
        }
        let name = file.get("name").map(|n| n.arg(0)).unwrap_or_default();
        if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
            continue;
        }
        let bytes = unpack_file(file)?;
        let (written_name, _) = write_new_unique(out_dir, &name, &bytes)?;
        extracted_map.insert(name, written_name);
    }
    if extracted_map.is_empty() {
        return Ok((0, Vec::new()));
    }
    let mut changed_footprints: Vec<(String, Sexpr)> = Vec::new();
    for fp in board.items_mut().iter_mut().filter(|n| n.key() == "footprint") {
        let mut fp_changed = false;
        for model in fp.items_mut().iter_mut().filter(|n| n.key() == "model") {
            let uri = model.arg(0);
            if let Some(embed_name) = uri.strip_prefix(EMBED_PREFIX)
                && let Some(written_name) = extracted_map.get(embed_name)
                && model.items().len() > 1
            {
                model.items_mut()[1] = quote(&format!("${{KIPRJMOD}}/3dmodels/{written_name}"));
                fp_changed = true;
            }
        }
        if fp_changed && let Some(id) = footprint_uuid(fp) {
            changed_footprints.push((id, fp.clone()));
        }
    }
    if let Some(ef_mut) = board.get_mut("embedded_files") {
        ef_mut.items_mut().retain(|c| {
            !(c.key() == "file"
                && c.get("type").is_some_and(|t| t.arg(0) == "model")
                && c.get("name").is_some_and(|n| extracted_map.contains_key(&n.arg(0))))
        });
    }
    Ok((extracted_map.len(), changed_footprints))
}

/// Extract embedded `model` files from `(embedded_files ...)` using KiCad's native codec.
pub(crate) fn extract_3d_models_from_board(
    board: &mut Sexpr,
    out_dir: &Path,
) -> Result<(usize, Vec<(String, Sexpr)>), String> {
    extract_3d_models_from_board_with(board, out_dir, super::embedded_files::unpack)
}

impl KicadBloodPane {
    pub(super) fn collect_3d_models(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Collect 3D Models works on PCB documents.".into());
        }
        let sheet = self.sheet()?;
        let board_dir = sheet.doc.path().parent().unwrap_or(Path::new(".")).to_owned();
        let mut board = sexpr::parse(&sheet.doc.text()?).map_err(|e| e.to_string())?;
        let (embedded, skipped, put_items) = collect_3d_models_in_board(&mut board, &board_dir)?;
        if embedded > 0 {
            let put_sections = board.get("embedded_files").cloned().into_iter().collect();
            let diff = ApplyBoardDiff {
                put_sections,
                delete_ids: Vec::new(),
                put_items,
            };
            sheet.doc.commit_apply_design_block(&diff)?;
            sheet.refresh()?;
        }
        self.message = Some(format!("Collected {embedded} 3D model(s) into board ({skipped} unresolved)."));
        Ok(())
    }

    pub(super) fn extract_3d_models(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Extract 3D Models works on PCB documents.".into());
        }
        let sheet = self.sheet()?;
        let out_dir = sheet.doc.path().parent().unwrap_or(Path::new(".")).join("3dmodels");
        let mut board = sexpr::parse(&sheet.doc.text()?).map_err(|e| e.to_string())?;
        let (count, put_items) = extract_3d_models_from_board(&mut board, &out_dir)?;
        if count > 0 {
            let ef = board
                .get("embedded_files")
                .cloned()
                .unwrap_or_else(|| list("embedded_files", []));
            let diff = ApplyBoardDiff {
                put_sections: vec![ef],
                delete_ids: Vec::new(),
                put_items,
            };
            sheet.doc.commit_apply_design_block(&diff)?;
            sheet.refresh()?;
        }
        self.message = Some(format!("Extracted {count} 3D model(s) to {}.", out_dir.display()));
        Ok(())
    }

    pub(super) fn edit_assembly(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let dir = self
            .sheet()
            .ok()
            .and_then(|s| s.doc.path().parent().map(Path::to_owned))
            .ok_or("Open a board or project first.")?;
        let existing = std::fs::read_dir(&dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.extension().is_some_and(|e| e == "kicad_mbasm"));
        let path = match existing {
            Some(p) => p,
            None => {
                let stem = self
                    .sheet()
                    .ok()
                    .and_then(|s| s.doc.path().file_stem().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| "assembly".into());
                let board_name = self
                    .sheet()
                    .ok()
                    .and_then(|s| s.doc.path().file_name().map(|n| n.to_string_lossy().into_owned()))
                    .unwrap_or_default();
                let body = json!({
                    "schema_version": 1,
                    "boards": [{ "id": "b1", "file": board_name, "position_mm": [0.0, 0.0, 0.0], "rotation_deg": [0.0, 0.0, 0.0] }],
                    "mates": []
                });
                let text = format!("{}\n", serde_json::to_string_pretty(&body).unwrap_or_default());
                let (_, p) = write_new_unique(&dir, &format!("{stem}.kicad_mbasm"), text.as_bytes())?;
                p
            }
        };
        self.open(path, None, cx);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr::atom;
    use base64::{Engine as _, engine::general_purpose::STANDARD};

    fn stub_encode(name: &str, bytes: &[u8]) -> Result<Sexpr, String> {
        Ok(list(
            "file",
            [
                list("name", [quote(name)]),
                list("type", [atom("model")]),
                list("data", [atom(&format!("|{}|", STANDARD.encode(bytes)))]),
                list("checksum", [quote("stub-murmur")]),
            ],
        ))
    }

    fn stub_decode(file: &Sexpr) -> Result<Vec<u8>, String> {
        let raw: String = file
            .get("data")
            .ok_or("Missing data")?
            .items()
            .iter()
            .skip(1)
            .flat_map(|p| p.text().chars().filter(|c| *c != '|' && !c.is_whitespace()).collect::<Vec<_>>())
            .collect();
        STANDARD.decode(raw).map_err(|e| e.to_string())
    }

    #[core::prelude::v1::test]
    fn collect_renames_distinct_same_basename_and_resolves_kicad10_var() {
        let dir = tempfile::tempdir().unwrap();
        let dir_a = dir.path().join("a");
        let dir_b = dir.path().join("b");
        let kicad_3d = dir.path().join("kicad_3d");
        std::fs::create_dir_all(&dir_a).unwrap();
        std::fs::create_dir_all(&dir_b).unwrap();
        std::fs::create_dir_all(&kicad_3d).unwrap();

        std::fs::write(dir_a.join("part.step"), b"MODEL_A_BYTES").unwrap();
        std::fs::write(dir_b.join("part.step"), b"MODEL_B_DIFFERENT_BYTES").unwrap();
        std::fs::write(kicad_3d.join("R_0603.step"), b"KICAD10_RES_BYTES").unwrap();

        let mut board = sexpr::parse(
            r#"(kicad_pcb (version 20261031)
                (footprint "L:U1" (uuid "f1") (model "a/part.step" (offset (xyz 0 0 0))))
                (footprint "L:U2" (uuid "f2") (model "b/part.step" (offset (xyz 0 0 0))))
                (footprint "L:R1" (uuid "f3") (model "${KICAD10_3DMODEL_DIR}/R_0603.step" (offset (xyz 0 0 0))))
            )"#,
        )
        .unwrap();

        let kicad_3d_str = kicad_3d.to_string_lossy().into_owned();
        let env_lookup = move |k: &str| (k == "KICAD10_3DMODEL_DIR").then(|| kicad_3d_str.clone());

        let (embedded, skipped, put_items) = collect_3d_models_in_board_with(
            &mut board,
            dir.path(),
            &[],
            &env_lookup,
            stub_encode,
            stub_decode,
        )
        .unwrap();
        assert_eq!((embedded, skipped), (3, 0));
        assert_eq!(put_items.len(), 3);

        let uris: Vec<String> = board.all("footprint").map(|fp| fp.get("model").unwrap().arg(0)).collect();
        assert_eq!(uris[0], "kicad-embed://part.step");
        assert_eq!(uris[1], "kicad-embed://part_2.step");
        assert_eq!(uris[2], "kicad-embed://R_0603.step");
        assert_eq!(board.get("embedded_files").unwrap().all("file").count(), 3);
    }

    #[core::prelude::v1::test]
    fn extract_never_overwrites_existing_file_and_updates_uri() {
        let dir = tempfile::tempdir().unwrap();
        let out_dir = dir.path().join("3dmodels");
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::write(out_dir.join("part.step"), b"EXISTING_USER_MODEL_DO_NOT_OVERWRITE").unwrap();

        let embedded_file = stub_encode("part.step", b"EXTRACTED_BOARD_MODEL").unwrap();
        let mut board = list(
            "kicad_pcb",
            [
                list("version", [sexpr::num(20261031.0)]),
                sexpr::parse(r#"(footprint "L:R1" (uuid "f1") (model "kicad-embed://part.step" (offset (xyz 0 0 0))))"#)
                    .unwrap(),
                list("embedded_files", [embedded_file]),
            ],
        );

        let (count, put_items) = extract_3d_models_from_board_with(&mut board, &out_dir, stub_decode).unwrap();
        assert_eq!(count, 1);
        assert_eq!(put_items.len(), 1);
        // Existing user file is untouched!
        assert_eq!(std::fs::read(out_dir.join("part.step")).unwrap(), b"EXISTING_USER_MODEL_DO_NOT_OVERWRITE");
        // Extracted model went to free filename part_2.step and footprint URI points there!
        assert_eq!(std::fs::read(out_dir.join("part_2.step")).unwrap(), b"EXTRACTED_BOARD_MODEL");
        assert_eq!(
            board.all("footprint").next().unwrap().get("model").unwrap().arg(0),
            "${KIPRJMOD}/3dmodels/part_2.step"
        );
    }

    #[core::prelude::v1::test]
    fn collect_and_extract_3d_models_real_document_zstd_and_atomic_undo() {
        let dir = tempfile::tempdir().unwrap();
        let src_model = dir.path().join("part.step");
        let payload = b"ISO-10303-21;\nHEADER;\nFILE_DESCRIPTION(('step'),'2;1');\nENDSEC;\nDATA;\nENDSEC;\nEND-ISO-10303-21;\n";
        std::fs::write(&src_model, payload).unwrap();

        let pcb = dir.path().join("models.kicad_pcb");
        std::fs::write(
            &pcb,
            r#"(kicad_pcb (version 20261031) (generator "pcbnew") (generator_version "10.0")
                (general (thickness 1.6)) (paper "A4")
                (layers (0 "F.Cu" signal) (31 "B.Cu" signal) (44 "Edge.Cuts" user))
                (setup (pad_to_mask_clearance 0))
                (net 0 "")
                (footprint "L:R1" (layer "F.Cu") (uuid "11111111-1111-4111-8111-111111111111") (at 10 10)
                    (model "part.step" (offset (xyz 0 0 0)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 0))))
            )
"#,
        )
        .unwrap();

        let mut doc = Document::open(&pcb).unwrap();
        let mut board = sexpr::parse(&doc.text().unwrap()).unwrap();
        let (embedded, skipped, put_items) = collect_3d_models_in_board(&mut board, dir.path()).unwrap();
        assert_eq!((embedded, skipped), (1, 0));
        let ef = board.get("embedded_files").cloned().expect("embedded_files section");
        let file_node = ef.all("file").next().expect("file node");
        assert!(file_node.get("checksum").is_some(), "KiCad attachment must include Murmur checksum");

        doc.commit_apply_design_block(&ApplyBoardDiff {
            put_sections: vec![ef],
            delete_ids: Vec::new(),
            put_items,
        })
        .unwrap();
        doc.save().unwrap();

        let saved_after_collect = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        assert!(saved_after_collect.get("embedded_files").is_some());
        assert_eq!(
            saved_after_collect.all("footprint").next().unwrap().get("model").unwrap().arg(0),
            "kicad-embed://part.step"
        );

        // Single undo restores both the footprint model URI and removes the embedded_files section.
        doc.undo().unwrap();
        doc.save().unwrap();
        let saved_after_undo = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        assert_eq!(
            saved_after_undo.all("footprint").next().unwrap().get("model").unwrap().arg(0),
            "part.step"
        );

        // Redo and extract back to 3dmodels/ with byte-for-byte parity via native DecodeEmbedded.
        doc.redo().unwrap();
        let mut board2 = sexpr::parse(&doc.text().unwrap()).unwrap();
        let out_dir = dir.path().join("3dmodels");
        let (extracted, put_items_ext) = extract_3d_models_from_board(&mut board2, &out_dir).unwrap();
        assert_eq!(extracted, 1);
        assert_eq!(std::fs::read(out_dir.join("part.step")).unwrap(), payload);
        let ef_after = board2
            .get("embedded_files")
            .cloned()
            .unwrap_or_else(|| list("embedded_files", []));
        doc.commit_apply_design_block(&ApplyBoardDiff {
            put_sections: vec![ef_after],
            delete_ids: Vec::new(),
            put_items: put_items_ext,
        })
        .unwrap();
        doc.save().unwrap();
        let saved_after_extract = sexpr::parse(&std::fs::read_to_string(&pcb).unwrap()).unwrap();
        assert_eq!(
            saved_after_extract.all("footprint").next().unwrap().get("model").unwrap().arg(0),
            "${KIPRJMOD}/3dmodels/part.step"
        );
    }
}
