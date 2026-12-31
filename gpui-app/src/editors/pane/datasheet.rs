//! KiCad's Show Datasheet (`common.Control.showDatasheet`, `sch_inspection_tool.cpp:1329-1391`,
//! `eda_doc.cpp:59-160`): resolves a selected/hovered schematic symbol's `Datasheet` property
//! (respecting active variant field overrides and `${...}` text variables), restricts targets to
//! `http(s)` URLs and allowlisted local document files, rejects paths to other servers than the
//! project's own before touching the filesystem, resolves relative files against `cwd` -> project dir -> sheet dir, and returns
//! a percent-encoded URL for `cx.open_url`.
//!
//! A `kicad-embed://name` address opens the file of that name kept in the symbol, the symbol it derives from,
//! or the schematic, whichever has it first. The symbol and footprint editors show the datasheet of the part on
//! screen (`sch_inspection_tool.cpp:1335`, `footprint_editor_control.cpp:949`).
use super::*;
use crate::editors::board_setup::project_of;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::Place;
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Document extensions allowed for local datasheet files (checked on the canonical target path).
const ALLOWED_EXTENSIONS: &[&str] = &[
    "doc", "docx", "gif", "htm", "html", "jpeg", "jpg", "md", "odt", "pdf", "png", "svg", "txt",
];

fn normalize_instance_path(path: &str) -> String {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        "/".to_owned()
    } else {
        format!("/{trimmed}")
    }
}

/// Find the matching `(path ...)` node inside `(instances ...)` for `(project, instance_path)`,
/// falling back to the sole matching path after Save As (mirroring `engine/instances.rs:place`).
fn find_instance_path<'a>(
    symbol: &'a Sexpr,
    project: Option<&str>,
    instance_path: &str,
) -> Option<&'a Sexpr> {
    let want_path = normalize_instance_path(instance_path);
    let mut matches: Vec<(String, &'a Sexpr)> = Vec::new();
    for instances in symbol.all("instances") {
        for proj in instances.all("project") {
            let proj_name = proj.arg(0);
            for path in proj.all("path") {
                if normalize_instance_path(&path.arg(0)) == want_path {
                    matches.push((proj_name.clone(), path));
                }
            }
        }
    }
    if let Some(want_proj) = project {
        if let Some((_, path)) = matches.iter().find(|(p, _)| p == want_proj) {
            return Some(*path);
        }
    }
    matches.first().map(|(_, path)| *path)
}

/// Read a symbol's active-variant `(field ...)` override for `field_name`, if present.
pub(super) fn symbol_variant_field(
    symbol: &Sexpr,
    project: Option<&str>,
    instance_path: Option<&str>,
    variant: Option<&str>,
    field_name: &str,
) -> Option<String> {
    let variant = variant.filter(|v| !v.is_empty())?;
    let inst_path = instance_path?;
    let path = find_instance_path(symbol, project, inst_path)?;
    for v in path.all("variant") {
        let vname = v.get("name").map(|n| n.arg(0)).unwrap_or_default();
        if vname != variant {
            continue;
        }
        for field in v.all("field") {
            let fname = field.get("name").map(|n| n.arg(0)).unwrap_or_default();
            if fname.eq_ignore_ascii_case(field_name) {
                return Some(field.get("value").map(|val| val.arg(0)).unwrap_or_default());
            }
        }
    }
    None
}

/// Read a symbol field for `${...}` expansion: checks active variant overrides before `part_field`.
pub(super) fn symbol_field_value(
    symbol: &Sexpr,
    project: Option<&str>,
    instance_path: Option<&str>,
    variant: Option<&str>,
    reference: Option<String>,
    name: &str,
) -> Option<String> {
    if name.eq_ignore_ascii_case("Datasheet") {
        return None;
    }
    if let Some(overridden) = symbol_variant_field(symbol, project, instance_path, variant, name) {
        return Some(overridden);
    }
    crate::engine::part_field(symbol, reference, name)
}

/// Read a schematic symbol's `Datasheet` property, honoring an active variant's `(field ...)` override.
pub(super) fn symbol_datasheet(
    symbol: &Sexpr,
    project: Option<&str>,
    instance_path: Option<&str>,
    variant: Option<&str>,
) -> Option<String> {
    if let Some(overridden) =
        symbol_variant_field(symbol, project, instance_path, variant, "Datasheet")
    {
        return Some(overridden);
    }
    symbol
        .all("property")
        .find(|p| p.arg(0).eq_ignore_ascii_case("Datasheet"))
        .map(|p| p.arg(1))
}

/// Extract a URI scheme (`[A-Za-z][A-Za-z0-9+.-]+:`) if present, excluding single-letter Windows drive prefixes (`C:`).
fn uri_scheme(text: &str) -> Option<&str> {
    let colon = text.find(':')?;
    // A single ASCII letter followed by `:` is a Windows drive path, not a URI scheme.
    if colon < 2 {
        return None;
    }
    let scheme = &text[..colon];
    let mut bytes = scheme.bytes();
    if !bytes.next()?.is_ascii_alphabetic() {
        return None;
    }
    if bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.')) {
        Some(scheme)
    } else {
        None
    }
}

fn is_windows_drive_path(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
}

/// Where a path leads by its spelling alone, before anything is touched.
#[derive(Debug, PartialEq)]
enum Reach {
    Local,
    /// `server/share` of a network path, in lower case. A device path such as `\\.\pipe` counts as one too.
    Network(String),
}

/// Reads `\\host\share`, any mix of slashes in it, and the `\\?\` forms that `fs::canonicalize` gives on Windows.
fn reach(text: &str) -> Reach {
    let text = text.replace('\\', "/");
    let Some(rest) = text.strip_prefix("//") else {
        return Reach::Local;
    };
    let rest = match rest.strip_prefix("?/") {
        Some(plain) if is_windows_drive_path(plain) => return Reach::Local,
        Some(long) => match long.get(..4) {
            Some(unc) if unc.eq_ignore_ascii_case("UNC/") => &long[4..],
            _ => long,
        },
        None => rest,
    };
    let share: Vec<&str> = rest.split('/').filter(|s| !s.is_empty()).take(2).collect();
    Reach::Network(share.join("/").to_lowercase())
}

/// The network shares that the person's own folders are on: those may be read, no other server is asked.
/// A mapped drive shows its share only in the canonical path.
fn shares_of(folders: &[Option<&Path>]) -> Vec<String> {
    let mut out = vec![];
    for folder in folders.iter().flatten() {
        for path in [Some(folder.to_path_buf()), fs::canonicalize(folder).ok()].into_iter().flatten() {
            if let Reach::Network(share) = reach(&path.to_string_lossy()) {
                out.push(share);
            }
        }
    }
    out
}

fn may_read(text: &str, shares: &[String]) -> bool {
    match reach(text) {
        Reach::Local => true,
        Reach::Network(share) => shares.contains(&share),
    }
}

fn percent_decode(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(format!("Invalid percent-encoding in '{input}'."));
            }
            let hi = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| format!("Invalid percent-encoding in '{input}'."))?;
            let lo = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| format!("Invalid percent-encoding in '{input}'."))?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| format!("Invalid UTF-8 in file URL '{input}'."))
}

fn percent_encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for b in segment.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The `file://` URL of a canonical path. The `\\?\` that Windows puts before one is left out, and a
/// network path becomes `file://server/share/…`.
pub(super) fn path_to_file_url(path: &Path) -> String {
    let text = path.to_string_lossy();
    let windows = text.starts_with(r"\\") || text.starts_with("//") || is_windows_drive_path(&text);
    // Elsewhere a backslash is a letter like any other.
    let text = if windows { text.replace('\\', "/") } else { text.into_owned() };
    let mut rest = text.as_str();
    let mut out = String::from("file://");
    if let Some(long) = rest.strip_prefix("//?/") {
        rest = long;
        if let Some(unc) = long.get(..4).filter(|p| p.eq_ignore_ascii_case("UNC/")) {
            rest = &long[unc.len()..];
        }
    } else if let Some(network) = rest.strip_prefix("//") {
        rest = network;
    }
    let network = matches!(reach(&text), Reach::Network(_));
    for (i, part) in rest.split('/').filter(|s| !s.is_empty()).enumerate() {
        if i > 0 || !network {
            out.push('/');
        }
        // `C:` stays as it is.
        let drive = i == 0 && is_windows_drive_path(rest);
        out.push_str(&if drive { part.to_owned() } else { percent_encode_segment(part) });
    }
    out
}

/// Pure check that a resolved local file path has an allowlisted document extension.
pub(super) fn is_allowed_document_path(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    let lower = ext.to_ascii_lowercase();
    ALLOWED_EXTENSIONS.contains(&lower.as_str())
}

fn validate_local_file(path: &Path, display: &str, shares: &[String]) -> Result<String, String> {
    let refused = || format!("Refused network datasheet path '{display}'.");
    let missing = || format!("Documentation file '{display}' not found.");
    // Even asking whether a file is there would greet its server.
    if !may_read(&path.to_string_lossy(), shares) {
        return Err(refused());
    }
    if !path.is_absolute() || !fs::metadata(path).map_err(|_| missing())?.is_file() {
        return Err(missing());
    }
    let canonical = fs::canonicalize(path).map_err(|_| missing())?;
    if !may_read(&canonical.to_string_lossy(), shares) {
        return Err(refused());
    }
    if !is_allowed_document_path(&canonical) {
        return Err(format!(
            "Refused unsupported local datasheet file type '{display}'."
        ));
    }
    Ok(path_to_file_url(&canonical))
}

/// The path in a `file://` address. Its `%20` and the like are read before variables are filled in, since a
/// folder's own name may have a `%`. A server is let through only for one of `shares`.
fn path_of_file_url(
    url: &str,
    shares: &[String],
    local_var: &dyn Fn(&str) -> Option<String>,
) -> Result<String, String> {
    let decoded = percent_decode(url)?;
    let rest = decoded
        .get(5..)
        .and_then(|r| r.strip_prefix("//"))
        .ok_or_else(|| format!("Refused unsupported datasheet address '{url}'."))?;
    // `file://server/share/…`, as `path_to_file_url` writes it.
    let named = crate::engine::expand_text(rest, local_var);
    let network = format!("//{named}");
    if !named.starts_with(['/', '\\'])
        && matches!(reach(&network), Reach::Network(_))
        && may_read(&network, shares)
    {
        return Ok(network);
    }
    // Any other `file://localhost/…` is this machine, the same as `file:///…`.
    let rest = match rest.split_once('/') {
        Some((host, _)) if host.eq_ignore_ascii_case("localhost") => &rest[host.len()..],
        _ => rest,
    };
    let mut filled = crate::engine::expand_text(rest, local_var);
    // `file:///${KIPRJMOD}/…`: the folder brings a slash of its own.
    if filled.starts_with("//") && !rest.starts_with("//") {
        filled.remove(0);
    }
    // `file://C:\…`, `file:///C:/…` and `file://\\server\…`, as a filled in folder gives on Windows.
    let whole = |t: &str| is_windows_drive_path(t) || t.starts_with(r"\\");
    let bare = filled.strip_prefix('/').filter(|t| whole(t)).unwrap_or(&filled);
    if whole(bare) {
        return Ok(bare.to_owned());
    }
    let remote = || format!("Refused remote file address '{url}'.");
    if !filled.starts_with('/') {
        return Err(remote());
    }
    Ok(filled)
}

/// The per-user folder for opened attachments. Not the shared temporary folder, where another account could put
/// a file of its own under the name first.
fn attachment_folder() -> Result<PathBuf, String> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from).filter(|p| p.is_absolute());
    let base = if cfg!(windows) {
        var("LOCALAPPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Caches"))
    } else {
        var("XDG_CACHE_HOME").or_else(|| var("HOME").map(|h| h.join(".cache")))
    };
    Ok(base.ok_or("There is no cache folder to open the embedded datasheet from.")?.join("backplane-ecad").join("embed"))
}

/// The file `name` in the first of `holders` that has it. Each may have an `embedded_files` section.
fn attached<'a>(name: &str, holders: &[&'a Sexpr]) -> Option<&'a Sexpr> {
    holders
        .iter()
        .flat_map(|h| h.all("embedded_files"))
        .flat_map(|files| files.all("file"))
        .find(|f| f.get("name").is_some_and(|n| n.arg(0) == name))
}

/// Writes an attachment where a viewer can open it, named after its content, and gives its address.
fn open_attachment(address: &str, holders: &[&Sexpr], folder: &Path) -> Result<String, String> {
    let name = address.split_once("://").map(|(_, name)| name).unwrap_or_default();
    let file = attached(name, holders).ok_or_else(|| format!("No embedded file is named '{name}'."))?;
    // Checked before anything is written.
    if !is_allowed_document_path(Path::new(name)) {
        return Err(format!("Refused unsupported embedded datasheet file type '{name}'."));
    }
    let ending = Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
    let bytes = super::embedded_files::unpack(file).map_err(|e| format!("Could not open '{name}': {e}."))?;
    let sum: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    let path = folder.join(format!("{sum}.{ending}"));
    if fs::read(&path).ok().as_deref() != Some(&bytes[..]) {
        let failed = |e: std::io::Error| format!("{} — {e}", folder.display());
        fs::create_dir_all(folder).map_err(failed)?;
        // A viewer never sees half a file.
        let mut part = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;
        std::io::Write::write_all(&mut part, &bytes).map_err(failed)?;
        part.persist(&path).map_err(|e| failed(e.error))?;
    }
    validate_local_file(&path, name, &shares_of(&[Some(folder)]))
}

/// The address that a footprint names: its Datasheet field, else the first web address in its description
/// (`generate_footprint_info.cpp:50`).
fn footprint_datasheet(footprint: &Sexpr) -> Option<String> {
    if let Some(url) = property(footprint, "Datasheet").filter(|u| !u.is_empty()) {
        return Some(url);
    }
    let text = footprint.get("descr")?.arg(0);
    let start = text.find("http:").or_else(|| text.find("https:"))?;
    let mut depth = 0;
    let mut url = String::new();
    for c in text[start..].chars() {
        if !c.is_ascii_graphic() || c == '"' {
            break;
        }
        match c {
            '(' => depth += 1,
            ')' if depth == 0 => break,
            ')' => depth -= 1,
            _ => {}
        }
        url.push(c);
    }
    if url.ends_with(['.', ',', ':', ';']) {
        url.pop();
    }
    Some(url)
}

fn property(item: &Sexpr, name: &str) -> Option<String> {
    item.all("property").find(|p| p.arg(0).eq_ignore_ascii_case(name)).map(|p| p.arg(1))
}

/// The library symbol that a placed one is drawn from: `lib_name` when it was changed in this sheet.
fn drawn_from<'a>(sheet: &'a Sexpr, symbol: &Sexpr) -> Option<&'a Sexpr> {
    let name = symbol.get("lib_name").or_else(|| symbol.get("lib_id"))?.arg(0);
    sheet.get("lib_symbols")?.all("symbol").find(|s| s.arg(0) == name)
}

fn normalize_separators(raw: &str) -> String {
    if cfg!(windows) {
        raw.replace('/', "\\")
    } else {
        raw.replace('\\', "/")
    }
}

/// Pure resolver for `common.Control.showDatasheet`.
///
/// - `web_var`: symbol fields (with variant overrides), sheet/title-block/variant/project text vars
///   (excluding local filesystem paths like `KIPRJMOD`/`FILEPATH` and all OS env vars).
/// - `local_var`: `KIPRJMOD`, `FILEPATH`, `KICAD*`, and OS env vars — ONLY applied to local paths.
/// - Relative local paths search `cwd` -> `project_dir` -> `sheet_dir` (`eda_doc.cpp:118-134`, `project_sch.cpp:54`).
pub(super) fn resolve_datasheet_target(
    raw: &str,
    cwd: Option<&Path>,
    project_dir: Option<&Path>,
    sheet_dir: Option<&Path>,
    web_var: &dyn Fn(&str) -> Option<String>,
    local_var: &dyn Fn(&str) -> Option<String>,
    embedded: &dyn Fn(&str) -> Result<String, String>,
) -> Result<String, String> {
    let shares = shares_of(&[project_dir, sheet_dir]);
    let expanded_web = crate::engine::expand_text(raw, web_var);
    let trimmed = expanded_web.trim();
    if trimmed.is_empty() || trimmed == "~" {
        return Err("No datasheet defined.".into());
    }

    if let Some(scheme) = uri_scheme(trimmed) {
        let lower = scheme.to_ascii_lowercase();
        if lower == "http" || lower == "https" {
            let after = trimmed
                .get(scheme.len()..)
                .and_then(|s| s.strip_prefix("://"))
                .unwrap_or("");
            let host = after.split(['/', '?', '#']).next().unwrap_or("");
            if host.is_empty() {
                return Err(format!("Refused unsupported datasheet address '{trimmed}'."));
            }
            // Do NOT expand local path variables (`KIPRJMOD`, `FILEPATH`) or OS env vars into web URLs.
            return Ok(trimmed.replace(' ', "%20"));
        }
        if lower == "file" {
            let path = normalize_separators(&path_of_file_url(trimmed, &shares, local_var)?);
            return validate_local_file(Path::new(&path), trimmed, &shares);
        }
        if lower == "kicad-embed" {
            return embedded(trimmed);
        }
        return Err(format!("Refused unsupported datasheet address '{trimmed}'."));
    }

    // Local path: allow `KIPRJMOD`, `FILEPATH`, `KICAD*`, and OS environment variables.
    let expanded = crate::engine::expand_text(trimmed, local_var);
    let local = expanded.trim();
    if local.is_empty() || local == "~" {
        return Err("No datasheet defined.".into());
    }
    if uri_scheme(local).is_some() {
        return Err(format!("Refused unsupported datasheet address '{local}'."));
    }
    let normalized = normalize_separators(local);
    if !may_read(&normalized, &shares) {
        return Err(format!("Refused network datasheet path '{local}'."));
    }
    let path = Path::new(&normalized);
    if path.is_absolute() || is_windows_drive_path(&normalized) {
        return validate_local_file(path, local, &shares);
    }

    for base in [cwd, project_dir, sheet_dir].into_iter().flatten() {
        let candidate = base.join(path);
        if candidate.exists() {
            return validate_local_file(&candidate, local, &shares);
        }
    }

    Err(format!("Documentation file '{local}' not found."))
}

/// Build the title-block variable map for a parsed schematic S-expression.
fn title_block_vars(sheet: &Sexpr) -> HashMap<String, String> {
    let mut vars = HashMap::new();
    for name in ["TITLE", "ISSUE_DATE", "REVISION", "COMPANY"] {
        vars.insert(name.to_owned(), String::new());
    }
    for i in 1..=9 {
        vars.insert(format!("COMMENT{i}"), String::new());
    }
    if let Some(block) = sheet.get("title_block") {
        for (key, name) in [
            ("title", "TITLE"),
            ("date", "ISSUE_DATE"),
            ("rev", "REVISION"),
            ("company", "COMPANY"),
        ] {
            if let Some(node) = block.get(key) {
                vars.insert(name.to_owned(), node.arg(0));
            }
        }
        for c in block.all("comment") {
            vars.insert(format!("COMMENT{}", c.arg(0)), c.arg(1));
        }
    }
    vars
}

/// Build the web-safe variable map (sheet/place, title block, project text vars, variant) for datasheet expansion.
/// Excludes local filesystem paths (`KIPRJMOD`, `FILEPATH`) and all OS environment variables.
pub(super) fn build_sheet_vars(
    parsed: &Sexpr,
    config: &Value,
    sheet_path: &Path,
    project_name: Option<&str>,
    place: Option<&Place>,
    active_variant: Option<&str>,
) -> HashMap<String, String> {
    let mut vars = title_block_vars(parsed);
    for (k, v) in crate::engine::of_project(config) {
        vars.insert(k, v);
    }
    if let Some(proj) = project_name {
        vars.insert("PROJECTNAME".into(), proj.to_owned());
    }
    if let Some(name) = sheet_path.file_name().and_then(|s| s.to_str()) {
        vars.insert("FILENAME".into(), name.to_owned());
        vars.insert("SHEETFILE".into(), name.to_owned());
    }
    if let Some(place) = place {
        vars.insert("SHEETNAME".into(), place.name.clone());
        vars.insert("SHEETPATH".into(), place.path.clone());
        vars.insert("#".into(), place.page.clone());
        vars.insert("##".into(), place.count.clone());
        if !place.file.is_empty() {
            vars.insert("SHEETFILE".into(), place.file.clone());
        }
        if place.projectless {
            vars.insert("PROJECTNAME".into(), String::new());
        }
    } else {
        vars.insert("SHEETNAME".into(), "Root".into());
        vars.insert("SHEETPATH".into(), "/".into());
    }
    let variant_str = active_variant.unwrap_or("");
    let variant_desc = config["schematic"]["variants"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|v| !variant_str.is_empty() && v["name"] == variant_str)
        .and_then(|v| v["description"].as_str())
        .unwrap_or_default();
    vars.insert("VARIANT".into(), variant_str.to_owned());
    vars.insert("VARIANTNAME".into(), variant_str.to_owned());
    vars.insert("VARIANT_DESC".into(), variant_desc.to_owned());
    vars
}

impl KicadBloodPane {
    /// Open the datasheet of the selected (or hovered) schematic symbol (`common.Control.showDatasheet`).
    pub(super) fn show_datasheet(&mut self, cx: &mut Context<Self>) {
        match self.mode() {
            EditorMode::Schematic => {}
            EditorMode::Symbol | EditorMode::Footprint => return self.show_part_datasheet(cx),
            _ => {
                self.message = Some("Show Datasheet works in the schematic, symbol and footprint editors.".into());
                return;
            }
        }
        let filter = self.ui.selection_filter.clone();
        let (uuid, sheet_text, sheet_path) = {
            let Ok(sheet) = self.sheet() else {
                return;
            };
            // Pick first selected symbol (resolving fields/pins to their owning symbol), or hovered symbol.
            let mut target_id = None;
            let selected = sheet.tools.ordered();
            if !selected.is_empty() {
                for id in selected {
                    let owner = if crate::engine::is_piece(id) {
                        sheet.doc.owner(id).unwrap_or(id)
                    } else {
                        id
                    };
                    if sheet.doc.filed(owner).is_ok_and(|f| f.key == "symbol") {
                        target_id = Some(owner);
                        break;
                    }
                }
            } else {
                let (tools, mut pick) = sheet.picking(&filter);
                let hit = pick.hit(tools.at());
                if let Some(hit_id) = hit {
                    let owner = if crate::engine::is_piece(hit_id) {
                        sheet.doc.owner(hit_id).unwrap_or(hit_id)
                    } else {
                        hit_id
                    };
                    if sheet.doc.filed(owner).is_ok_and(|f| f.key == "symbol") {
                        target_id = Some(owner);
                    }
                }
            }

            let Some(symbol_id) = target_id else {
                self.message = Some("Select a symbol to show its datasheet.".into());
                return;
            };

            let uuid = match sheet.doc.uuid(symbol_id) {
                Ok(u) if !u.is_empty() => u,
                Ok(_) => {
                    self.message = Some("Selected symbol has no UUID.".into());
                    return;
                }
                Err(e) => {
                    self.message = Some(e);
                    return;
                }
            };
            let sheet_text = match sheet.doc.text() {
                Ok(t) => t,
                Err(e) => {
                    self.message = Some(e);
                    return;
                }
            };
            (uuid, sheet_text, sheet.doc.path().to_path_buf())
        };

        let parsed = match sexpr::parse(&sheet_text) {
            Ok(s) => s,
            Err(e) => {
                self.message = Some(format!("Could not parse schematic: {e}"));
                return;
            }
        };
        let Some(symbol) = parsed
            .all("symbol")
            .find(|s| s.get("uuid").is_some_and(|u| u.arg(0).eq_ignore_ascii_case(&uuid)))
        else {
            self.message = Some("Could not find selected symbol in sheet.".into());
            return;
        };

        let sheet_dir = sheet_path.parent().map(Path::to_path_buf);
        let root_path = self.schematic_root_path();
        let root_base = root_path.as_deref().unwrap_or(&sheet_path);
        let project_file = root_base.with_extension("kicad_pro");
        let project_dir = project_file.parent().map(Path::to_path_buf);
        let project_name = root_base
            .file_stem()
            .and_then(|s| s.to_str())
            .map(str::to_owned);
        let (raw_inst_path, _) = self.active_kicad_sheet_path();
        let instance_path = if raw_inst_path.is_empty() {
            Some("/".to_owned())
        } else {
            Some(raw_inst_path)
        };
        let place = self
            .hierarchy
            .tree
            .as_ref()
            .and_then(|t| sheet_pages::place(t, &self.hierarchy.active_path));
        let active_variant = match root_path.as_deref() {
            Some(root) => match crate::engine::agents::current_variant_for_path(root, 1) {
                Ok(v) => v,
                Err(e) => {
                    self.message = Some(format!("Could not determine active variant: {e}"));
                    return;
                }
            },
            None => None,
        };

        let raw = symbol_datasheet(
            symbol,
            project_name.as_deref(),
            instance_path.as_deref(),
            active_variant.as_deref(),
        )
        .unwrap_or_default();

        let config = project_of(root_base).unwrap_or(Value::Null);
        let vars = build_sheet_vars(
            &parsed,
            &config,
            &sheet_path,
            project_name.as_deref(),
            place.as_ref(),
            active_variant.as_deref(),
        );

        let reference = project_name.as_deref().and_then(|proj| {
            crate::engine::reference_unit(symbol, proj, instance_path.as_deref()).map(|(r, _)| r)
        });

        let web_var = |name: &str| -> Option<String> {
            if let Some(v) = symbol_field_value(
                symbol,
                project_name.as_deref(),
                instance_path.as_deref(),
                active_variant.as_deref(),
                reference.clone(),
                name,
            ) {
                return Some(v);
            }
            vars.get(name).cloned()
        };
        let local_var = |name: &str| -> Option<String> {
            if name == "KIPRJMOD" {
                return project_dir.as_ref().map(|d| d.to_string_lossy().into_owned());
            }
            if name == "FILEPATH" {
                return Some(sheet_path.display().to_string());
            }
            std::env::var(name).ok()
        };

        // KiCad keeps the schematic's own files in the root sheet.
        let root_sheet = root_path
            .as_deref()
            .filter(|root| *root != sheet_path)
            .and_then(|root| fs::read_to_string(root).ok())
            .and_then(|text| sexpr::parse(&text).ok());
        let holders: Vec<&Sexpr> =
            drawn_from(&parsed, symbol).into_iter().chain([&parsed]).chain(root_sheet.as_ref()).collect();
        let embedded = |address: &str| open_attachment(address, &holders, &attachment_folder()?);

        let cwd = std::env::current_dir().ok();
        match resolve_datasheet_target(
            &raw,
            cwd.as_deref(),
            project_dir.as_deref(),
            sheet_dir.as_deref(),
            &web_var,
            &local_var,
            &embedded,
        ) {
            Ok(url) => {
                cx.open_url(&url);
                self.message = Some(format!("Opened datasheet: {url}"));
            }
            Err(err) => {
                self.message = Some(err);
            }
        }
    }

    /// The same for the part on screen in the symbol or footprint editor.
    fn show_part_datasheet(&mut self, cx: &mut Context<Self>) {
        let Some(library) = self.libraries.get(&self.mode()) else {
            self.message = Some("Open a part to show its datasheet.".into());
            return;
        };
        let library = library.read(cx);
        let result = match (library.current_cell(), library.current_symbol_for_check()) {
            (Some(own), Some((whole, _))) => part_datasheet(&library.doc, own, &whole, &|address, holders| {
                open_attachment(address, holders, &attachment_folder()?)
            }),
            _ => Err("Choose a part to show its datasheet.".into()),
        };
        self.message = Some(match result {
            Ok(url) => {
                cx.open_url(&url);
                format!("Opened datasheet: {url}")
            }
            Err(why) => why,
        });
    }
}

/// The datasheet of a part in a library: `own` as the file has it, `whole` with what it takes from its parent.
fn part_datasheet(
    doc: &crate::editors::library::LibDoc,
    own: &Sexpr,
    whole: &Sexpr,
    embedded: &dyn Fn(&str, &[&Sexpr]) -> Result<String, String>,
) -> Result<String, String> {
    let raw = if doc.symbols {
        property(whole, "Datasheet").unwrap_or_default()
    } else {
        footprint_datasheet(own).ok_or("No datasheet found in the footprint.")?
    };
    let base = doc.base(own);
    let holders: Vec<&Sexpr> = [Some(own), base.as_ref()].into_iter().flatten().collect();
    let web_var = |name: &str| property(whole, name).filter(|_| !name.eq_ignore_ascii_case("Datasheet"));
    let folder = doc.path.parent();
    resolve_datasheet_target(
        &raw,
        std::env::current_dir().ok().as_deref(),
        folder,
        None,
        &web_var,
        &|name| std::env::var(name).ok(),
        &|address| embedded(address, &holders),
    )
}

#[cfg(test)]
mod tests {
    use core::prelude::v1::test;
    use super::*;
    use tempfile::tempdir;

    fn unasked(address: &str) -> Result<String, String> {
        panic!("{address} is not in the file")
    }

    #[test]
    fn refuses_empty_tilde_unsafe_schemes_and_network_paths() {
        let none = |_: &str| None;
        assert_eq!(
            resolve_datasheet_target("", None, None, None, &none, &none, &unasked),
            Err("No datasheet defined.".into())
        );
        assert_eq!(
            resolve_datasheet_target("~", None, None, None, &none, &none, &unasked),
            Err("No datasheet defined.".into())
        );
        assert_eq!(
            resolve_datasheet_target("   ", None, None, None, &none, &none, &unasked),
            Err("No datasheet defined.".into())
        );

        for bad in [
            "javascript:alert(1)",
            "foo:bar",
            "file://host/x",
            "file:////host/share/x.pdf",
            r"\\host\share\doc.pdf",
            r"\/host/share/x.pdf",
            r"/\host/share/x.pdf",
            "//host/share/x.pdf",
            "kicad_embed://spec.pdf",
            "kicad-other://spec.pdf",
        ] {
            let err = resolve_datasheet_target(bad, None, None, None, &none, &none, &unasked).unwrap_err();
            assert!(err.contains(bad), "for {bad}: got {err}");
        }
    }

    #[test]
    fn windows_paths_with_letters_beyond_ascii_and_of_shares_become_urls() {
        for (path, url) in [
            (r"\\?\C:\Übersicht\a.pdf", "file:///C:/%C3%9Cbersicht/a.pdf"),
            (r"\\?\Ü", "file://%C3%9C"),
            (r"\\?\UNC\Server\share\a b.pdf", "file://Server/share/a%20b.pdf"),
            (r"\\server\share\ü.pdf", "file://server/share/%C3%BC.pdf"),
            (r"C:\a\b.pdf", "file:///C:/a/b.pdf"),
            ("/home/ü/a.pdf", "file:///home/%C3%BC/a.pdf"),
            (r"/home/a\b.pdf", "file:///home/a%5Cb.pdf"),
        ] {
            assert_eq!(path_to_file_url(Path::new(path)), url);
        }
    }

    #[test]
    fn only_the_share_of_the_project_is_read() {
        let shares = [r"\\?\UNC\Firm\Boards\amp", r"\\firm\boards\amp"].map(|p| match reach(p) {
            Reach::Network(share) => share,
            Reach::Local => panic!("{p} is on a server"),
        });
        assert_eq!(shares, ["firm/boards", "firm/boards"]);
        for ok in [r"\\firm\boards\amp\a.pdf", r"\/FIRM/Boards\x\a.pdf", r"\\?\UNC\firm\boards\a.pdf", r"\\?\C:\a.pdf", r"Z:\a.pdf", "/a.pdf"] {
            assert!(may_read(ok, &shares), "{ok}");
        }
        for bad in [r"\\evil\boards\a.pdf", r"\\firm\other\a.pdf", r"\\?\UNC\evil\boards\a.pdf", r"\\.\pipe\boards", "//firm", r"\\?\Ü\a.pdf", r"\\"] {
            assert!(!may_read(bad, &shares), "{bad}");
        }
        assert!(!may_read(r"\\firm\boards\a.pdf", &[]));
    }

    #[test]
    fn file_addresses_take_the_project_folder() {
        let shares = ["firm/boards".to_owned(), "localhost/c$".to_owned()];
        let at = |folder: &'static str| move |name: &str| (name == "KIPRJMOD").then(|| folder.to_owned());
        for (url, folder, path) in [
            ("file://${KIPRJMOD}/docs/a%20b.pdf", "/home/p/100% done", "/home/p/100% done/docs/a b.pdf"),
            ("file:///${KIPRJMOD}/a.pdf", "/home/p", "/home/p/a.pdf"),
            ("file://${KIPRJMOD}/a.pdf", r"C:\Übung", r"C:\Übung/a.pdf"),
            ("file:///${KIPRJMOD}/a.pdf", r"C:\p", r"C:\p/a.pdf"),
            ("file://${KIPRJMOD}/a.pdf", r"\\firm\boards", r"\\firm\boards/a.pdf"),
            ("FILE://localhost/a.pdf", "", "/a.pdf"),
            ("file:///C:/a.pdf", "", "C:/a.pdf"),
            ("file://localhost/C:/docs/a.pdf", "", "C:/docs/a.pdf"),
            ("file://LocalHost/${KIPRJMOD}/a.pdf", "/home/p", "/home/p/a.pdf"),
            ("file://localhost/${KIPRJMOD}/a.pdf", r"C:\p", r"C:\p/a.pdf"),
            ("file://localhost/c%24/a.pdf", "", "//localhost/c$/a.pdf"),
            ("file://Firm/Boards/a%20b.pdf", "", "//Firm/Boards/a b.pdf"),
            ("file:////Firm/Boards/a.pdf", "", "//Firm/Boards/a.pdf"),
            ("file:///firm/boards/a.pdf", "", "/firm/boards/a.pdf"),
        ] {
            assert_eq!(path_of_file_url(url, &shares, &at(folder)).as_deref(), Ok(path), "{url}");
        }
        assert!(path_of_file_url("file://host/a.pdf", &shares, &at("")).is_err());
        for url in ["file://firm/other/a.pdf", "file://firm/../boards/a.pdf", "file://evil/boards/a.pdf"] {
            assert!(path_of_file_url(url, &shares, &at("")).is_err(), "{url}");
        }
        // What we write for a file on a share is read back as that file.
        for path in [r"\\Firm\Boards\a b#1.pdf", r"\\?\UNC\Firm\Boards\a b#1.pdf"] {
            let url = path_to_file_url(Path::new(path));
            assert_eq!(path_of_file_url(&url, &shares, &at("")).as_deref(), Ok("//Firm/Boards/a b#1.pdf"));
        }
        assert!(path_of_file_url("file://${NOBODY}/a.pdf", &shares, &at("")).is_err());

        let dir = tempdir().unwrap();
        let folder = dir.path().join("100% Übung");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("a b.pdf"), "%PDF-1.4").unwrap();
        fs::write(folder.join("a.exe"), "").unwrap();
        let none = |_: &str| None;
        let own = |name: &str| (name == "KIPRJMOD").then(|| folder.to_string_lossy().into_owned());
        let open = |url: &str| resolve_datasheet_target(url, None, Some(&folder), None, &none, &own, &unasked);
        let url = open("file://${KIPRJMOD}/a%20b.pdf").unwrap();
        assert!(url.ends_with("/100%25%20%C3%9Cbung/a%20b.pdf"), "{url}");
        assert_eq!(open("${KIPRJMOD}/a b.pdf"), Ok(url));
        assert!(open("file://${KIPRJMOD}/a.exe").unwrap_err().contains("file type"));
    }

    #[test]
    fn strips_windows_verbatim_prefix_in_file_url() {
        assert_eq!(
            path_to_file_url(Path::new(r"\\?\C:\a b.pdf")),
            "file:///C:/a%20b.pdf"
        );
        assert_eq!(
            path_to_file_url(Path::new(r"\\?\C:\docs\a b#1.pdf")),
            "file:///C:/docs/a%20b%231.pdf"
        );
    }

    #[test]
    fn web_url_leaves_api_token_kiprjmod_filepath_and_env_unexpanded() {
        let web = |name: &str| match name {
            "VALUE" => Some("LM358".into()),
            _ => None,
        };
        let local = |name: &str| match name {
            "KIPRJMOD" => Some("/home/person/proj".into()),
            "FILEPATH" => Some("/home/person/proj/root.kicad_sch".into()),
            "KICAD_API_TOKEN" => Some("secret-token".into()),
            "SOME_TOKEN" => Some("super-secret".into()),
            _ => None,
        };

        let url = resolve_datasheet_target(
            "https://example.com/${VALUE}.pdf?t=${KICAD_API_TOKEN}&p=${KIPRJMOD}&f=${FILEPATH}&k=${SOME_TOKEN}",
            None,
            None,
            None,
            &web,
            &local,
            &unasked,
        )
        .unwrap();
        assert_eq!(
            url,
            "https://example.com/LM358.pdf?t=${KICAD_API_TOKEN}&p=${KIPRJMOD}&f=${FILEPATH}&k=${SOME_TOKEN}"
        );
    }

    #[test]
    fn allowlist_and_canonical_target_refuse_disallowed_types_and_symlinks() {
        assert!(is_allowed_document_path(Path::new("/docs/spec.pdf")));
        assert!(is_allowed_document_path(Path::new("/docs/notes.MD")));
        assert!(!is_allowed_document_path(Path::new("/docs/evil.desktop")));
        assert!(!is_allowed_document_path(Path::new("/docs/evil.hta")));
        assert!(!is_allowed_document_path(Path::new("/docs/evil.chm")));
        assert!(!is_allowed_document_path(Path::new("/docs/evil.exe")));

        let dir = tempdir().unwrap();
        let desktop = dir.path().join("evil.desktop");
        fs::write(&desktop, "[Desktop Entry]\nExec=sh -c true\n").unwrap();
        let none = |_: &str| None;

        let err = resolve_datasheet_target(
            desktop.to_str().unwrap(),
            None,
            Some(dir.path()),
            None,
            &none,
            &none,
            &unasked,
        )
        .unwrap_err();
        assert!(err.contains("Refused"), "got: {err}");

        #[cfg(unix)]
        {
            let link = dir.path().join("doc.pdf");
            std::os::unix::fs::symlink(&desktop, &link).unwrap();
            let err = resolve_datasheet_target(
                link.to_str().unwrap(),
                None,
                Some(dir.path()),
                None,
                &none,
                &none,
                &unasked,
            )
            .unwrap_err();
            assert!(err.contains("Refused"), "symlink to .desktop must be refused, got: {err}");
        }
    }

    #[test]
    fn relative_path_prefers_project_root_over_external_child_and_encodes_url() {
        let tmp = tempdir().unwrap();
        let cwd = tmp.path().join("cwd");
        let root = tmp.path().join("root");
        let child = tmp.path().join("external_child");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::create_dir_all(child.join("docs")).unwrap();

        let root_pdf = root.join("docs").join("a b#1.pdf");
        let child_pdf = child.join("docs").join("a b#1.pdf");
        fs::write(&root_pdf, "%PDF-1.4 root").unwrap();
        fs::write(&child_pdf, "%PDF-1.4 child").unwrap();

        let none = |_: &str| None;
        let url = resolve_datasheet_target(
            r"docs\a b#1.pdf",
            Some(&cwd),
            Some(&root),
            Some(&child),
            &none,
            &none,
            &unasked,
        )
        .unwrap();
        assert!(url.starts_with("file:///"), "got: {url}");
        assert!(url.contains("/root/docs/a%20b%231.pdf"), "expected root file encoded, got: {url}");
        assert!(!url.contains("/external_child/"), "should prefer root over child: {url}");
    }

    #[test]
    fn variant_override_and_save_as_sole_project_fallback() {
        let sym = sexpr::parse(
            r#"(symbol (lib_id "Device:R")
                (property "Datasheet" "https://example.com/base.pdf")
                (instances (project "OldName" (path "/A/" (reference "R1") (unit 1)
                    (variant (name "Alt") (field (name "Datasheet") (value "https://example.com/alt.pdf")))))))"#,
        )
        .unwrap();
        assert_eq!(
            symbol_datasheet(&sym, Some("OldName"), Some("/A"), None).as_deref(),
            Some("https://example.com/base.pdf")
        );
        assert_eq!(
            symbol_datasheet(&sym, Some("OldName"), Some("/A"), Some("Alt")).as_deref(),
            Some("https://example.com/alt.pdf")
        );
        // After Save As to "NewName", the sole existing project entry for "/A" still resolves.
        assert_eq!(
            symbol_datasheet(&sym, Some("NewName"), Some("/A"), Some("Alt")).as_deref(),
            Some("https://example.com/alt.pdf")
        );
    }

    #[test]
    fn shared_child_uses_human_sheetname_and_instance_reference() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("Left")).unwrap();
        fs::create_dir_all(root.join("Right")).unwrap();
        fs::write(root.join("Left/R10.pdf"), "%PDF-1.4 left").unwrap();
        fs::write(root.join("Right/R20.pdf"), "%PDF-1.4 right").unwrap();

        let sheet = sexpr::parse(
            r#"(kicad_sch
                (symbol (lib_id "Device:R")
                    (property "Reference" "R10")
                    (property "Datasheet" "${SHEETNAME}/${REFERENCE}.pdf")
                    (instances (project "Demo"
                        (path "/root-uuid/left-uuid" (reference "R10") (unit 1))
                        (path "/root-uuid/right-uuid" (reference "R20") (unit 1))))))"#,
        )
        .unwrap();
        let sym = sheet.all("symbol").next().unwrap();
        let raw = symbol_datasheet(sym, Some("Demo"), Some("/root-uuid/right-uuid"), None).unwrap();

        for (inst_uuid, sheet_name, want_suffix) in [
            ("/root-uuid/left-uuid", "Left", "/Left/R10.pdf"),
            ("/root-uuid/right-uuid", "Right", "/Right/R20.pdf"),
        ] {
            let place = Place {
                name: sheet_name.into(),
                path: format!("/{sheet_name}/"),
                page: "2".into(),
                count: "3".into(),
                file: "child.kicad_sch".into(),
                ..Default::default()
            };
            let vars = build_sheet_vars(
                &sheet,
                &Value::Null,
                &root.join("child.kicad_sch"),
                Some("Demo"),
                Some(&place),
                None,
            );
            let reference = crate::engine::reference_unit(sym, "Demo", Some(inst_uuid)).map(|(r, _)| r);
            let web_var = |name: &str| {
                if let Some(v) = symbol_field_value(sym, Some("Demo"), Some(inst_uuid), None, reference.clone(), name) {
                    return Some(v);
                }
                vars.get(name).cloned()
            };
            let none = |_: &str| None;
            let url = resolve_datasheet_target(&raw, None, Some(root), Some(root), &web_var, &none, &unasked)
                .unwrap();
            assert!(url.ends_with(want_suffix), "for {sheet_name}: expected {want_suffix}, got {url}");
        }
    }

    #[test]
    fn variant_field_override_expands_inside_datasheet_expression() {
        let tmp = tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join("docs")).unwrap();
        fs::write(root.join("docs/BASE_V.pdf"), "%PDF-1.4 base").unwrap();
        fs::write(root.join("docs/ALT_V.pdf"), "%PDF-1.4 alt").unwrap();

        let sym = sexpr::parse(
            r#"(symbol (lib_id "Device:R")
                (property "Reference" "R1")
                (property "VendorCode" "BASE_V")
                (property "Datasheet" "docs/${VendorCode}.pdf")
                (instances (project "Demo"
                    (path "/A" (reference "R1") (unit 1))
                    (path "/B" (reference "R2") (unit 1)
                        (variant (name "Alt") (field (name "VendorCode") (value "ALT_V")))))))"#,
        )
        .unwrap();

        let raw = symbol_datasheet(&sym, Some("Demo"), Some("/B"), Some("Alt")).unwrap();
        let web_b = |name: &str| {
            symbol_field_value(&sym, Some("Demo"), Some("/B"), Some("Alt"), Some("R2".into()), name)
        };
        let web_a = |name: &str| {
            symbol_field_value(&sym, Some("Demo"), Some("/A"), Some("Alt"), Some("R1".into()), name)
        };
        let none = |_: &str| None;

        let url_b = resolve_datasheet_target(&raw, None, Some(root), None, &web_b, &none, &unasked).unwrap();
        let url_a = resolve_datasheet_target(&raw, None, Some(root), None, &web_a, &none, &unasked).unwrap();
        assert!(url_b.ends_with("/docs/ALT_V.pdf"), "expected variant override on /B, got: {url_b}");
        assert!(url_a.ends_with("/docs/BASE_V.pdf"), "expected base VendorCode on /A, got: {url_a}");
    }

    #[test]
    fn a_footprint_names_its_datasheet_as_in_kicad() {
        let of = |text: &str| footprint_datasheet(&sexpr::parse(text).unwrap());
        for (descr, url) in [
            ("SOIC (see https://a.b/c(1).pdf), 8 pins", Some("https://a.b/c(1).pdf")),
            ("from http://a.b/c.pdf.", Some("http://a.b/c.pdf")),
            ("https://a.b/ü.pdf", Some("https://a.b/")),
            ("https://first.x http://second.x", Some("http://second.x")),
            ("0402 resistor", None),
        ] {
            assert_eq!(of(&format!("(footprint \"R\" (descr \"{descr}\") (property \"Datasheet\" \"\"))")).as_deref(), url, "{descr}");
        }
        let own = r#"(footprint "R" (descr "http://a.b") (property "Datasheet" "kicad-embed://a.pdf"))"#;
        assert_eq!(of(own).as_deref(), Some("kicad-embed://a.pdf"));
        assert_eq!(of(r#"(footprint "R")"#), None);
    }

    #[test]
    fn a_library_part_looks_in_itself_and_then_in_its_parent() {
        use crate::editors::library::LibDoc;
        let lib = r#"(kicad_symbol_lib (version 20241209) (generator "x")
            (symbol "Base" (property "Datasheet" "kicad-embed://${Family}.pdf") (property "Family" "base") (embedded_files (file (name "base.pdf"))))
            (symbol "Own" (extends "Base") (property "Family" "own") (embedded_files (file (name "own.pdf")))))"#;
        let doc = LibDoc::from_text(Path::new("/nowhere/a.kicad_sym"), lib).unwrap();
        let own = doc.cells().iter().find(|c| c.arg(0) == "Own").unwrap();
        let mut whole = doc.base(own).unwrap();
        whole.items_mut().retain(|n| n.arg(0) != "Family");
        whole.items_mut().push(own.get("property").unwrap().clone());
        let said = part_datasheet(&doc, own, &whole, &|address, holders| {
            let names: Vec<_> = holders.iter().filter_map(|h| h.at(&["embedded_files", "file", "name"])).map(|n| n.arg(0)).collect();
            Ok(format!("{address} {}", names.join(" ")))
        });
        assert_eq!(said.as_deref(), Ok("kicad-embed://own.pdf own.pdf base.pdf"));

        let doc = LibDoc::from_text(Path::new("/nowhere/a.kicad_mod"), r#"(footprint "R" (version 20241229) (descr "see https://a.b/c.pdf"))"#).unwrap();
        let cell = doc.cell(0).unwrap();
        assert_eq!(part_datasheet(&doc, cell, cell, &|a, _| unasked(a)).as_deref(), Ok("https://a.b/c.pdf"));
        let doc = LibDoc::from_text(Path::new("/nowhere/a.kicad_mod"), r#"(footprint "R" (version 20241229) (descr "a part"))"#).unwrap();
        let cell = doc.cell(0).unwrap();
        assert_eq!(part_datasheet(&doc, cell, cell, &|a, _| unasked(a)).unwrap_err(), "No datasheet found in the footprint.");
    }

    #[test]
    fn the_symbol_drawn_is_the_changed_one_when_there_is_one() {
        let sheet = sexpr::parse(r#"(kicad_sch (lib_symbols (symbol "D:R" (a)) (symbol "R_1" (b))))"#).unwrap();
        let from = |t: &str| drawn_from(&sheet, &sexpr::parse(t).unwrap()).map(|s| s.arg(0));
        assert_eq!(from(r#"(symbol (lib_id "D:R"))"#).as_deref(), Some("D:R"));
        assert_eq!(from(r#"(symbol (lib_name "R_1") (lib_id "D:R"))"#).as_deref(), Some("R_1"));
        assert_eq!(from(r#"(symbol (lib_id "D:C"))"#), None);
    }

    #[test]
    #[ignore = "requires the native attachment codec"]
    fn embedded_file_opens_as_the_datasheet() {
        use super::super::embedded_files::attachment;
        use crate::editors::sexpr::{list, quote};
        let dir = tempdir().unwrap();
        let folder = dir.path().join("cache/embed");
        let holder = |files: Vec<Sexpr>| list("symbol", [list("embedded_files", files)]);
        let symbol = holder(vec![attachment("a b.PDF", b"%PDF symbol").unwrap(), attachment("run.desktop", b"x").unwrap()]);
        let sheet = holder(vec![attachment("a b.PDF", b"%PDF sheet").unwrap(), attachment("sheet.txt", b"text").unwrap()]);
        let none = |_: &str| None;
        let open = |url: &str, holders: &[&Sexpr]| {
            resolve_datasheet_target(url, None, None, None, &none, &none, &|a| open_attachment(a, holders, &folder))
        };
        let read = |url: &str| fs::read(path_of_file_url(url, &[], &none).unwrap()).unwrap();
        let both = [&symbol, &sheet];

        assert!(open("kicad-embed://nobody.pdf", &both).unwrap_err().contains("nobody.pdf"));
        assert!(open("kicad-embed://run.desktop", &both).unwrap_err().contains("file type"));
        assert!(!folder.exists(), "nothing is written for a refused one");

        let url = open("kicad-embed://a b.PDF", &both).unwrap();
        assert!(url.ends_with(".pdf"), "{url}");
        assert_eq!(read(&url), b"%PDF symbol");
        assert_eq!(read(&open("KICAD-EMBED://a b.PDF", &[&sheet]).unwrap()), b"%PDF sheet");
        assert_eq!(read(&open("kicad-embed://sheet.txt", &both).unwrap()), b"text");
        // A copy that something changed since is written anew.
        fs::write(path_of_file_url(&url, &[], &none).unwrap(), "changed").unwrap();
        assert_eq!(open("kicad-embed://a b.PDF", &both), Ok(url.clone()));
        assert_eq!(read(&url), b"%PDF symbol");

        let mut bad = attachment("bad.pdf", b"%PDF").unwrap();
        bad.set(list("checksum", [quote("00")]));
        assert!(open("kicad-embed://bad.pdf", &[&holder(vec![bad])]).unwrap_err().contains("checksum"));
    }
}
