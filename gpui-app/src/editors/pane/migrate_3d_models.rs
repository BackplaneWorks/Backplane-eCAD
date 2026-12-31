//! KiCad's Migrate 3D Models (`pcbnew.GlobalEdit.migrate3DModels`,
//! `pcbnew/tools/global_edit_tool.cpp:311-321`,
//! `pcbnew/dialogs/dialog_migrate_3d_models.cpp`,
//! `common/filename_resolver.cpp:275-296,399-449`).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value as JsonValue;

use super::*;
use crate::editors::lib_tables;
use crate::editors::sexpr::{self, Sexpr, quote};

pub(super) const KEEP_EXISTING_OPTION: &str = "(keep existing reference)";
const KICAD_EMBED_PREFIX: &str = "kicad-embed://";

/// Accepted replacement extensions (`dialog_migrate_3d_models.cpp:62-75`).
/// Used as an acceptance list only; equal-score ties break by case-insensitive display name.
const STEP_EXTENSIONS: [&str; 7] = [
    "step", "stp", "stpz", "step.gz", "stp.gz", "iges", "igs",
];

/// Ordered 3D model path variables checked for relative resolution and catalog scan.
const MODEL_3D_ENV_VARS: [&str; 7] = [
    "KICAD10_3DMODEL_DIR",
    "KICAD9_3DMODEL_DIR",
    "KICAD8_3DMODEL_DIR",
    "KICAD7_3DMODEL_DIR",
    "KICAD6_3DMODEL_DIR",
    "KISYS3DMOD",
    "BACKPLANE_KICAD_LIBRARY",
];

/// Portable 3D model path variables eligible for `shorten_3d_model_path` (excludes
/// `BACKPLANE_KICAD_LIBRARY` so saved boards remain portable to stock KiCad).
const SHORTEN_3D_ENV_VARS: [&str; 6] = [
    "KICAD10_3DMODEL_DIR",
    "KICAD9_3DMODEL_DIR",
    "KICAD8_3DMODEL_DIR",
    "KICAD7_3DMODEL_DIR",
    "KICAD6_3DMODEL_DIR",
    "KISYS3DMOD",
];

/// Legacy 3D model variables that fall back to `KICAD10_3DMODEL_DIR` when unset
/// (`common/common.cpp:596`).
const LEGACY_3D_ENV_VARS: [&str; 5] = [
    "KICAD9_3DMODEL_DIR",
    "KICAD8_3DMODEL_DIR",
    "KICAD7_3DMODEL_DIR",
    "KICAD6_3DMODEL_DIR",
    "KISYS3DMOD",
];

/// Discover the runtime's default `share/kicad/3dmodels` directory when `KICAD10_3DMODEL_DIR`
/// is not explicitly set (`common_settings.cpp:1018`), filtering out explicit/legacy
/// `KICAD*_3DMODEL_DIR` overrides so an explicit `KICAD9_3DMODEL_DIR` is never adopted as the
/// KiCad 10 default.
pub(super) fn default_kicad10_3dmodel_dir_for(
    platform: crate::editors::symbol_browser::HostPlatform,
    env_get: &dyn Fn(&str) -> Option<String>,
    runtimes: &[PathBuf],
) -> Option<String> {
    let filtered = |k: &str| {
        if matches!(
            k,
            "KICAD10_3DMODEL_DIR" | "KICAD9_3DMODEL_DIR" | "KICAD_3DMODEL_DIR"
        ) {
            None
        } else {
            env_get(k)
        }
    };
    crate::editors::symbol_browser::library_folders_for("3DMODEL", platform, &filtered, runtimes)
        .into_iter()
        .find(|p| p.is_dir())
        .map(|p| {
            let normalized: PathBuf = p.components().collect();
            normalized.to_string_lossy().into_owned()
        })
}

pub(crate) fn default_kicad10_3dmodel_dir() -> Option<String> {
    default_kicad10_3dmodel_dir_for(
        crate::editors::symbol_browser::HostPlatform::current(),
        &|k| std::env::var(k).ok(),
        &kicad_blood_sys::runtime_dirs(),
    )
}

/// Resolve a 3D model environment variable with KiCad's built-in `KICAD10_3DMODEL_DIR` default
/// and legacy `KICAD6..9_3DMODEL_DIR` / `KISYS3DMOD` fallback (`common.cpp:596`).
pub(crate) fn resolve_3d_env_var(
    var: &str,
    default_3d_dir: Option<&str>,
    base_lookup: &dyn Fn(&str) -> Option<String>,
) -> Option<String> {
    if let Some(v) = base_lookup(var)
        && !v.trim().is_empty()
    {
        return Some(v);
    }
    if var == "KICAD10_3DMODEL_DIR" {
        return default_3d_dir
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned);
    }
    if LEGACY_3D_ENV_VARS.contains(&var) {
        return resolve_3d_env_var("KICAD10_3DMODEL_DIR", default_3d_dir, base_lookup);
    }
    None
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct CatalogEntry {
    pub abs_path: PathBuf,
    pub stem: String,
    pub parent: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MatchCandidate {
    pub abs_path: Option<PathBuf>,
    pub display: String,
    pub score: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct MissingWrlRow {
    pub original: String,
    pub occurrences: usize,
    pub candidates: Vec<MatchCandidate>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Migrate3DModelsForm {
    pub mark: Option<crate::engine::Mark>,
    pub project_dir: Option<PathBuf>,
    pub board_dir: Option<PathBuf>,
    pub rows: Vec<MissingWrlRow>,
    pub settings_vars: BTreeMap<String, String>,
    pub default_3d_dir: Option<String>,
    pub search_dirs: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Migrate3DModelsPlan {
    pub rewrites: Vec<Sexpr>,
    pub models_updated: usize,
}

/// True if `name` has a `.wrl` or `.wrz` extension (case-insensitive).
pub(super) fn is_wrl_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.len() > 4 && lower.ends_with(".wrl")) || (lower.len() > 4 && lower.ends_with(".wrz"))
}

/// True if `name` has one of `STEP_EXTENSIONS` (case-insensitive).
pub(super) fn is_step_extension(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    STEP_EXTENSIONS.iter().any(|ext| {
        lower.len() > ext.len() + 1
            && lower.ends_with(ext)
            && lower.as_bytes()[lower.len() - ext.len() - 1] == b'.'
    })
}

/// Strip known 3D extensions, lowercase, and fold `-` / `' '` to `_`
/// (`dialog_migrate_3d_models.cpp:85-115`).
pub(super) fn normalize_stem(name: &str) -> String {
    const STRIP: [&str; 9] = [
        ".step.gz", ".stp.gz", ".wrl", ".wrz", ".step", ".stp", ".stpz", ".iges", ".igs",
    ];
    let mut stem = name.to_owned();
    let lower = stem.to_ascii_lowercase();
    for ext in STRIP {
        if lower.len() > ext.len() && lower.ends_with(ext) {
            stem.truncate(stem.len() - ext.len());
            break;
        }
    }
    stem.to_lowercase()
        .replace('-', "_")
        .replace(' ', "_")
}

/// Classic iterative Levenshtein edit distance on Unicode scalar values
/// (`dialog_migrate_3d_models.cpp:119-149`).
pub(super) fn levenshtein(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }
    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr = vec![0usize; n + 1];
    for i in 1..=m {
        curr[0] = i;
        for j in 1..=n {
            let cost = usize::from(a_chars[i - 1] != b_chars[j - 1]);
            curr[j] = (curr[j - 1] + 1)
                .min(prev[j] + 1)
                .min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

fn filename_part(raw: &str) -> &str {
    let s = raw.strip_prefix(KICAD_EMBED_PREFIX).unwrap_or(raw);
    s.rsplit(['/', '\\']).next().unwrap_or(s)
}

fn parent_dir_part(raw: &str) -> String {
    let s = raw.strip_prefix(KICAD_EMBED_PREFIX).unwrap_or(raw);
    let mut parts = s.rsplit(['/', '\\']);
    let _file = parts.next();
    parts.next().unwrap_or("").to_owned()
}

fn collect_embedded_names(node: &Sexpr) -> HashSet<String> {
    let mut names = HashSet::new();
    for ef in node.all("embedded_files") {
        for f in ef.all("file") {
            let n = f.get("name").map(|x| x.arg(0)).unwrap_or_default();
            if !n.is_empty() {
                names.insert(n);
            }
        }
    }
    names
}

/// Read `system.extra_3d_search_dirs` from `kicad_common.json`
/// (`common_settings.cpp:477`, `dialog_migrate_3d_models.cpp:459`).
pub(super) fn parse_extra_3d_search_dirs(json_text: &str) -> Vec<PathBuf> {
    let Ok(root) = serde_json::from_str::<JsonValue>(json_text) else {
        return Vec::new();
    };
    let Some(arr) = root
        .get("system")
        .and_then(|s| s.get("extra_3d_search_dirs"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn load_extra_3d_search_dirs() -> Vec<PathBuf> {
    let Some(dir) = crate::engine::kicad_settings() else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(dir.join("kicad_common.json")) else {
        return Vec::new();
    };
    parse_extra_3d_search_dirs(&text)
}

/// Collect configured 3D model search directories (env vars, project `3dshapes`, and
/// `system.extra_3d_search_dirs`) with deduplication.
pub(super) fn collect_3d_search_dirs(
    project_dir: Option<&Path>,
    extra_dirs: &[PathBuf],
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_dir = |p: PathBuf| {
        if p.as_os_str().is_empty() {
            return;
        }
        let key = std::fs::canonicalize(&p)
            .unwrap_or_else(|_| p.clone())
            .to_string_lossy()
            .to_lowercase();
        if seen.insert(key) {
            out.push(p);
        }
    };

    for var in MODEL_3D_ENV_VARS {
        if let Some(val) = env_lookup(var)
            && !val.trim().is_empty()
        {
            push_dir(PathBuf::from(val.trim()));
        }
    }
    if let Some(prj) = project_dir {
        let shapes = prj.join("3dshapes");
        if shapes.is_dir() {
            push_dir(shapes);
        }
    }
    for dir in extra_dirs {
        let expanded = expand_env_str(&dir.to_string_lossy(), project_dir, env_lookup);
        push_dir(PathBuf::from(expanded));
    }
    out
}

/// Expand `${VAR}` and `$(VAR)` tokens using `project_dir` (for `KIPRJMOD`) and `env_lookup`.
pub(crate) fn expand_env_str(
    raw: &str,
    project_dir: Option<&Path>,
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'$' && i + 1 < bytes.len() && (bytes[i + 1] == b'{' || bytes[i + 1] == b'(') {
            let close = if bytes[i + 1] == b'{' { b'}' } else { b')' };
            if let Some(rel_end) = bytes[i + 2..].iter().position(|&b| b == close) {
                let var = &raw[i + 2..i + 2 + rel_end];
                let val = if var == "KIPRJMOD" {
                    project_dir.map(|p| p.to_string_lossy().into_owned())
                } else {
                    resolve_3d_env_var(var, None, env_lookup)
                };
                if let Some(v) = val {
                    out.push_str(&v);
                } else {
                    out.push_str(&raw[i..i + 3 + rel_end]);
                }
                i += 3 + rel_end;
                continue;
            }
        }
        let ch = raw[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Resolve a 3D model path following `FILENAME_RESOLVER::ResolvePath`
/// (`filename_resolver.cpp:275-296, 399-449`):
/// - `kicad-embed://<name>` checks ONLY footprint and board embedded files.
/// - External paths never consult embedded files; plain relative paths check project/board dir
///   and then configured 3D search directories (`KICAD10_3DMODEL_DIR`, etc.).
pub(super) fn resolve_3d_model_exists(
    raw: &str,
    project_dir: Option<&Path>,
    board_dir: Option<&Path>,
    search_dirs: &[PathBuf],
    fp_embedded: &HashSet<String>,
    board_embedded: &HashSet<String>,
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> bool {
    if let Some(name) = raw.strip_prefix(KICAD_EMBED_PREFIX) {
        return fp_embedded.contains(name) || board_embedded.contains(name);
    }

    let expanded = expand_env_str(raw, project_dir, env_lookup);
    let candidate = PathBuf::from(&expanded);
    if candidate.is_absolute() {
        return candidate.is_file();
    }

    // Relative path: check project dir, board dir, then configured 3D search dirs.
    if let Some(prj) = project_dir
        && prj.join(&candidate).is_file()
    {
        return true;
    }
    if let Some(brd) = board_dir
        && Some(brd) != project_dir
        && brd.join(&candidate).is_file()
    {
        return true;
    }
    for dir in search_dirs {
        if dir.join(&candidate).is_file() {
            return true;
        }
    }
    false
}

/// Collect unresolved `.wrl` / `.wrz` model references across all footprints on `board_root`.
pub(super) fn collect_missing_wrl_models(
    board_root: &Sexpr,
    project_dir: Option<&Path>,
    board_dir: Option<&Path>,
    search_dirs: &[PathBuf],
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> Vec<(String, usize)> {
    let board_embedded = collect_embedded_names(board_root);
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();

    for fp in board_root
        .items()
        .iter()
        .skip(1)
        .filter(|n| matches!(n.key(), "footprint" | "module"))
    {
        let fp_embedded = collect_embedded_names(fp);
        for model in fp.all("model") {
            let fn_str = model.arg(0);
            if fn_str.is_empty() || !is_wrl_extension(&fn_str) {
                continue;
            }
            if resolve_3d_model_exists(
                &fn_str,
                project_dir,
                board_dir,
                search_dirs,
                &fp_embedded,
                &board_embedded,
                env_lookup,
            ) {
                continue;
            }
            *counts.entry(fn_str).or_insert(0) += 1;
        }
    }

    counts.into_iter().collect()
}

/// Loop-safe recursive scan of `dirs` for STEP-family replacement files
/// (`dialog_migrate_3d_models.cpp:469-525`).
pub(super) fn build_step_catalog(dirs: &[PathBuf]) -> Vec<CatalogEntry> {
    let mut catalog = Vec::new();
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
    let mut seen_files: HashSet<String> = HashSet::new();

    let mut stack: Vec<PathBuf> = dirs.iter().rev().cloned().collect();
    while let Some(dir) = stack.pop() {
        let Ok(canon_dir) = std::fs::canonicalize(&dir) else {
            continue;
        };
        if !canon_dir.is_dir() || !visited_dirs.insert(canon_dir.clone()) {
            continue;
        }
        let Ok(rd) = std::fs::read_dir(&canon_dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
        children.sort();
        for path in children {
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                continue;
            };
            if !is_step_extension(&name) {
                continue;
            }
            let abs = std::fs::canonicalize(&path).unwrap_or(path);
            let key = abs.to_string_lossy().to_lowercase();
            if !seen_files.insert(key) {
                continue;
            }
            let parent = abs
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_owned();
            catalog.push(CatalogEntry {
                stem: normalize_stem(&name),
                parent,
                abs_path: abs,
            });
        }
    }

    catalog
}

/// Rank STEP-family catalog entries for a single missing WRL reference
/// (`dialog_migrate_3d_models.cpp:529-588`).
/// Equal scores sort by case-insensitive display string (`"<filename>   —   <parent>"`).
pub(super) fn rank_candidates_for(wrl_filename: &str, catalog: &[CatalogEntry]) -> Vec<MatchCandidate> {
    let wrl_stem = normalize_stem(filename_part(wrl_filename));
    let wrl_parent = parent_dir_part(wrl_filename);
    let wrl_len = wrl_stem.chars().count();
    let max_dist = 2usize.max(wrl_len / 4);

    let mut ranked: Vec<MatchCandidate> = Vec::new();
    for entry in catalog {
        let score = if entry.stem == wrl_stem {
            if !wrl_parent.is_empty() && entry.parent.eq_ignore_ascii_case(&wrl_parent) {
                1000
            } else {
                800
            }
        } else {
            let dist = levenshtein(&entry.stem, &wrl_stem);
            if dist <= max_dist {
                500 - (dist as i32) * 10
            } else {
                0
            }
        };

        if score > 0 {
            let fname = entry
                .abs_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("");
            let suffix = if score < 800 { " (similar name)" } else { "" };
            let display = format!("{fname}   \u{2014}   {}{suffix}", entry.parent);
            ranked.push(MatchCandidate {
                abs_path: Some(entry.abs_path.clone()),
                display,
                score,
            });
        }
    }

    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.display.to_lowercase().cmp(&b.display.to_lowercase()))
            .then_with(|| a.abs_path.cmp(&b.abs_path))
    });
    ranked.truncate(15);

    // Disambiguate colliding display labels (e.g. /A/Parts.3dshapes/X.step vs
    // /B/Parts.3dshapes/X.step) with full paths so every choice in the dropdown is distinct.
    let mut display_counts: HashMap<String, usize> = HashMap::new();
    for cand in &ranked {
        *display_counts.entry(cand.display.to_lowercase()).or_insert(0) += 1;
    }
    for cand in &mut ranked {
        if display_counts
            .get(&cand.display.to_lowercase())
            .is_some_and(|&n| n > 1)
            && let Some(abs) = &cand.abs_path
        {
            let fname = abs.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let full = abs.to_string_lossy().replace('\\', "/");
            let suffix = if cand.score < 800 { " (similar name)" } else { "" };
            cand.display = format!("{fname}   \u{2014}   {full}{suffix}");
        }
    }

    ranked.push(MatchCandidate {
        abs_path: None,
        display: KEEP_EXISTING_OPTION.to_owned(),
        score: 0,
    });
    ranked
}

/// Shorten an absolute replacement path to `${KICAD10_3DMODEL_DIR}/...` or `${KIPRJMOD}/...`
/// when round-trip resolution confirms the shortened path points back to the same file.
pub(super) fn shorten_3d_model_path(
    abs_path: &Path,
    project_dir: Option<&Path>,
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> String {
    let canon_target = std::fs::canonicalize(abs_path).unwrap_or_else(|_| abs_path.to_path_buf());
    let mut prefixes: Vec<(&str, PathBuf)> = Vec::new();
    for var in SHORTEN_3D_ENV_VARS {
        if let Some(val) = env_lookup(var)
            && !val.trim().is_empty()
        {
            prefixes.push((var, PathBuf::from(val.trim())));
        }
    }
    if let Some(prj) = project_dir {
        prefixes.push(("KIPRJMOD", prj.to_path_buf()));
    }

    for (var, base) in prefixes {
        let canon_base = std::fs::canonicalize(&base).unwrap_or(base);
        if let Ok(rel) = canon_target.strip_prefix(&canon_base) {
            let rel_str = rel.to_string_lossy().replace('\\', "/");
            if !rel_str.is_empty() {
                let shortened = format!("${{{var}}}/{rel_str}");
                let roundtrip = PathBuf::from(expand_env_str(&shortened, project_dir, env_lookup));
                if std::fs::canonicalize(&roundtrip).is_ok_and(|p| p == canon_target) {
                    return shortened;
                }
            }
        }
    }

    abs_path.to_string_lossy().replace('\\', "/")
}

/// Rewrite ONLY the filename atom of matching UNRESOLVED `(model "<old>" ...)` children on
/// affected footprints, preserving `(offset ...)`, `(scale ...)`, `(rotate ...)`, `(opacity ...)`,
/// `(hide ...)`, and every other footprint child untouched. Rechecks `resolve_3d_model_exists`
/// per footprint so a valid per-footprint `kicad-embed://` model on F1 is never overwritten when
/// F2 is missing the same embedded name.
pub(super) fn plan_migrate_3d_models(
    board_root: &Sexpr,
    replacements: &HashMap<String, String>,
    project_dir: Option<&Path>,
    board_dir: Option<&Path>,
    search_dirs: &[PathBuf],
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> Migrate3DModelsPlan {
    let board_embedded = collect_embedded_names(board_root);
    let mut rewrites = Vec::new();
    let mut models_updated = 0usize;

    for fp in board_root
        .items()
        .iter()
        .skip(1)
        .filter(|n| matches!(n.key(), "footprint" | "module"))
    {
        let fp_embedded = collect_embedded_names(fp);
        let mut updated_fp = fp.clone();
        let mut fp_changed = false;
        for child in updated_fp.items_mut().iter_mut().skip(1) {
            if child.key() != "model" {
                continue;
            }
            let old = child.arg(0);
            if let Some(new_path) = replacements.get(&old)
                && !new_path.is_empty()
                && new_path != &old
                && !resolve_3d_model_exists(
                    &old,
                    project_dir,
                    board_dir,
                    search_dirs,
                    &fp_embedded,
                    &board_embedded,
                    env_lookup,
                )
                && let Some(slot) = child.items_mut().get_mut(1)
            {
                *slot = quote(new_path);
                fp_changed = true;
                models_updated += 1;
            }
        }
        if fp_changed {
            rewrites.push(updated_fp);
        }
    }

    Migrate3DModelsPlan {
        rewrites,
        models_updated,
    }
}

/// Verify every selected replacement file still exists on disk before shortening and rewriting.
pub(super) fn checked_selected_replacements(
    rows: &[MissingWrlRow],
    chosen_indices: &[usize],
    project_dir: Option<&Path>,
    env_lookup: &dyn Fn(&str) -> Option<String>,
) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    for (row, &chosen_idx) in rows.iter().zip(chosen_indices.iter()) {
        if let Some(cand) = row.candidates.get(chosen_idx)
            && let Some(abs) = &cand.abs_path
        {
            if !abs.is_file() {
                return Err(format!(
                    "Selected replacement model no longer exists: {}",
                    abs.display()
                ));
            }
            let shortened = shorten_3d_model_path(abs, project_dir, env_lookup);
            map.insert(row.original.clone(), shortened);
        }
    }
    Ok(map)
}

impl Form {
    pub(super) fn lay_out_migrate_3d_models(&mut self, data: Migrate3DModelsForm) {
        self.migrate_3d = data;
        self.head("Unresolved WRL / WRZ 3D models (choose replacement)");
        let rows = self.migrate_3d.rows.clone();
        for row in &rows {
            let label = if row.occurrences > 1 {
                format!("{} (×{})", row.original, row.occurrences)
            } else {
                row.original.clone()
            };
            let first = row.candidates[0].display.clone();
            let rest = row.candidates.iter().skip(1).map(|c| c.display.clone());
            self.one(label, &first, rest);
            // Without a 3D preview, only auto-select exact-stem matches (score >= 800);
            // default fuzzy-only matches to "(keep existing reference)".
            if row.candidates[0].score < 800
                && let Some(field) = self.fields.last_mut()
                && let Value::One(_, at) = &mut field.value
            {
                *at = row.candidates.len().saturating_sub(1);
            }
        }
        self.active = if self.fields.len() > 1 { 1 } else { 0 };
    }

    fn migrate_3d_chosen_indices(&self) -> Vec<usize> {
        self.migrate_3d
            .rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                self.fields
                    .get(1 + i)
                    .and_then(|f| match f.value {
                        Value::One(_, idx) => Some(idx),
                        _ => None,
                    })
                    .unwrap_or_else(|| row.candidates.len().saturating_sub(1))
            })
            .collect()
    }

    pub(super) fn migrate_3d_replacements(&self) -> Result<HashMap<String, String>, String> {
        let base_lookup = |k: &str| lib_tables::env_with_settings(&self.migrate_3d.settings_vars, k);
        let env_lookup = |k: &str| {
            resolve_3d_env_var(k, self.migrate_3d.default_3d_dir.as_deref(), &base_lookup)
        };
        let chosen = self.migrate_3d_chosen_indices();
        checked_selected_replacements(
            &self.migrate_3d.rows,
            &chosen,
            self.migrate_3d.project_dir.as_deref(),
            &env_lookup,
        )
    }

    pub(super) fn migrate_3d_models_said(&self) -> Result<String, String> {
        let replacements = self.migrate_3d_replacements()?;
        if replacements.is_empty() {
            return Err("No replacements selected (all set to keep existing)".into());
        }
        let total_models: usize = self
            .migrate_3d
            .rows
            .iter()
            .filter(|r| replacements.contains_key(&r.original))
            .map(|r| r.occurrences)
            .sum();
        Ok(format!(
            "Replaces {} unique WRL reference{} ({} model instance{})",
            replacements.len(),
            if replacements.len() == 1 { "" } else { "s" },
            total_models,
            if total_models == 1 { "" } else { "s" }
        ))
    }
}

impl KicadBloodPane {
    pub(in super::super) fn open_migrate_3d_models(&mut self, cx: &Context<Self>) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Migrate 3D Models is only available in the PCB Editor.".into());
        }
        let project_dir = self
            .project
            .read(cx)
            .project()
            .and_then(|p| p.file.parent().map(Path::to_path_buf))
            .or_else(|| {
                self.sheets
                    .get(&EditorMode::Pcb)
                    .and_then(|s| s.doc.path().parent().map(Path::to_path_buf))
            });
        let (doc_path, revision, mark, board_dir, text) = {
            let sheet = self.board()?.0;
            (
                sheet.doc.path().to_owned(),
                sheet.doc.revision(),
                Some(sheet.doc.mark()),
                sheet.doc.path().parent().map(Path::to_path_buf),
                sheet.doc.text()?,
            )
        };

        let board_root = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", doc_path.display()))?;
        let settings_vars = lib_tables::load_kicad_common_vars();
        let default_3d_dir = default_kicad10_3dmodel_dir();
        let extra_dirs = load_extra_3d_search_dirs();
        let base_lookup = |k: &str| lib_tables::env_with_settings(&settings_vars, k);
        let env_lookup = |k: &str| resolve_3d_env_var(k, default_3d_dir.as_deref(), &base_lookup);
        let search_dirs =
            collect_3d_search_dirs(project_dir.as_deref(), &extra_dirs, &env_lookup);

        let missing = collect_missing_wrl_models(
            &board_root,
            project_dir.as_deref(),
            board_dir.as_deref(),
            &search_dirs,
            &env_lookup,
        );
        if missing.is_empty() {
            self.message = Some("No unresolved WRL / WRZ 3D model references found on this board.".into());
            return Ok(());
        }

        let catalog = build_step_catalog(&search_dirs);
        let rows: Vec<MissingWrlRow> = missing
            .into_iter()
            .map(|(original, occurrences)| {
                let candidates = rank_candidates_for(&original, &catalog);
                MissingWrlRow {
                    original,
                    occurrences,
                    candidates,
                }
            })
            .collect();

        let mut form = Form::new(Kind::Migrate3DModels, doc_path, revision);
        form.lay_out_migrate_3d_models(Migrate3DModelsForm {
            mark,
            project_dir,
            board_dir,
            rows,
            settings_vars,
            default_3d_dir,
            search_dirs,
        });
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_migrate_3d_models(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let replacements = form.migrate_3d_replacements()?;
        if replacements.is_empty() {
            self.message = Some("No 3D model references changed.".into());
            return Ok(());
        }
        let expected_mark = form.migrate_3d.mark;
        let project_dir = form.migrate_3d.project_dir.clone();
        let board_dir = form.migrate_3d.board_dir.clone();
        let search_dirs = form.migrate_3d.search_dirs.clone();
        let settings_vars = form.migrate_3d.settings_vars.clone();
        let default_3d_dir = form.migrate_3d.default_3d_dir.clone();
        let path = form.path.clone();

        let _person = crate::engine::person_turn();
        let sheet = self.board()?.0;
        if sheet.doc.path() != path {
            return Err("Another board is open now. Close this and open it again.".into());
        }
        let _turn = sheet.doc.turn()?;
        if expected_mark.is_some_and(|m| sheet.doc.mark() != m) {
            return Err("Board changed while Migrate 3D Models was open; reopen to apply.".into());
        }
        let text = sheet.doc.text()?;
        let board_root = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let base_lookup = |k: &str| lib_tables::env_with_settings(&settings_vars, k);
        let env_lookup = |k: &str| resolve_3d_env_var(k, default_3d_dir.as_deref(), &base_lookup);
        let plan = plan_migrate_3d_models(
            &board_root,
            &replacements,
            project_dir.as_deref(),
            board_dir.as_deref(),
            &search_dirs,
            &env_lookup,
        );
        if plan.rewrites.is_empty() {
            self.message = Some("No 3D model references changed.".into());
            return Ok(());
        }
        let fp_count = plan.rewrites.len();
        sheet.doc.rewrite("Migrate 3D models", &plan.rewrites)?;
        sheet.refresh()?;
        self.message = Some(format!(
            "Migrated {} 3D model reference{} across {} footprint{}.",
            plan.models_updated,
            if plan.models_updated == 1 { "" } else { "s" },
            fp_count,
            if fp_count == 1 { "" } else { "s" }
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn parse_pcb(src: &str) -> Sexpr {
        sexpr::parse(src).expect("valid pcb sexpr")
    }

    #[test]
    fn embedded_uri_vs_external_relative_and_ranking_controls() {
        let tmp = std::env::temp_dir().join(format!(
            "bp_migrate3d_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        let prj = tmp.join("prj");
        let lib3d = tmp.join("lib3d");
        let extra = tmp.join("extra3d");
        std::fs::create_dir_all(prj.join("parts")).unwrap();
        std::fs::create_dir_all(lib3d.join("Resistor_SMD.3dshapes")).unwrap();
        std::fs::create_dir_all(lib3d.join("parts")).unwrap();
        std::fs::create_dir_all(extra.join("Custom.3dshapes")).unwrap();

        // Existing external WRL in KICAD10_3DMODEL_DIR/parts/Present.wrl (plain relative resolves!).
        std::fs::write(lib3d.join("parts").join("Present.wrl"), "#VRML").unwrap();
        // STEP + IGES in same folder: equal score must sort X.iges before X.step!
        std::fs::write(
            lib3d.join("Resistor_SMD.3dshapes").join("R_0603.step"),
            "ISO-10303-21;",
        )
        .unwrap();
        std::fs::write(
            lib3d.join("Resistor_SMD.3dshapes").join("R_0603.iges"),
            "IGES",
        )
        .unwrap();
        // Extra search dir candidate.
        std::fs::write(
            extra.join("Custom.3dshapes").join("MyPart.stp"),
            "ISO-10303-21;",
        )
        .unwrap();

        // Parse system.extra_3d_search_dirs from kicad_common.json.
        let extra_json = format!(
            r#"{{ "system": {{ "extra_3d_search_dirs": [ "{}" ] }} }}"#,
            extra.to_string_lossy().replace('\\', "\\\\")
        );
        let parsed_extra = parse_extra_3d_search_dirs(&extra_json);
        assert_eq!(parsed_extra, vec![extra.clone()]);

        let vars: HashMap<String, String> = [(
            "KICAD10_3DMODEL_DIR".to_owned(),
            lib3d.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect();
        let env_lookup = |k: &str| vars.get(k).cloned();
        let search_dirs = collect_3d_search_dirs(Some(&prj), &parsed_extra, &env_lookup);

        let board = parse_pcb(
            r#"(kicad_pcb (version 20260206)
                (embedded_files (file (name "X.wrl") (type model) (data |AAAA|)))
                (footprint "R:0603" (uuid "00000000-0000-0000-0000-000000000001")
                    (model "kicad-embed://X.wrl" (offset (xyz 0 0 0)))
                    (model "parts/X.wrl" (offset (xyz 1 2 3)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 90)))
                    (model "parts/Present.wrl" (offset (xyz 0 0 0)))
                    (model "${KICAD9_3DMODEL_DIR}/Resistor_SMD.3dshapes/R-0603.wrl" (offset (xyz 0 0 0)))
                    (model "Custom.3dshapes/MyPart.wrl" (offset (xyz 0 0 0)))
                    (model "${KICAD10_3DMODEL_DIR}/Resistor_SMD.3dshapes/R_0603.step" (offset (xyz 0 0 0)))))"#,
        );

        let missing = collect_missing_wrl_models(
            &board,
            Some(&prj),
            Some(&prj),
            &search_dirs,
            &env_lookup,
        );
        let missing_names: Vec<&str> = missing.iter().map(|(s, _)| s.as_str()).collect();
        // kicad-embed://X.wrl is satisfied by embedded_files, parts/Present.wrl resolves via
        // KICAD10_3DMODEL_DIR, and .step is not a WRL; parts/X.wrl MUST still be missing despite
        // embedded X.wrl having the same basename!
        assert_eq!(
            missing_names,
            vec![
                "${KICAD9_3DMODEL_DIR}/Resistor_SMD.3dshapes/R-0603.wrl",
                "Custom.3dshapes/MyPart.wrl",
                "parts/X.wrl",
            ]
        );

        let catalog = build_step_catalog(&search_dirs);
        // R-0603.wrl normalizes to r_0603; R_0603.iges and R_0603.step both score 1000,
        // and equal scores sort case-insensitively by filename then parent (iges before step).
        let cands = rank_candidates_for(
            "${KICAD9_3DMODEL_DIR}/Resistor_SMD.3dshapes/R-0603.wrl",
            &catalog,
        );
        assert_eq!(cands[0].score, 1000);
        assert!(cands[0].display.starts_with("R_0603.iges"));
        assert_eq!(cands[1].score, 1000);
        assert!(cands[1].display.starts_with("R_0603.step"));
        assert_eq!(cands.last().unwrap().display, KEEP_EXISTING_OPTION);

        // Extra search dir candidate found for MyPart.wrl.
        let extra_cands = rank_candidates_for("Custom.3dshapes/MyPart.wrl", &catalog);
        assert_eq!(extra_cands[0].score, 1000);
        assert!(extra_cands[0].display.starts_with("MyPart.stp"));

        // Path shortening round-trips back to ${KICAD10_3DMODEL_DIR}/...
        let shortened = shorten_3d_model_path(
            &lib3d.join("Resistor_SMD.3dshapes").join("R_0603.step"),
            Some(&prj),
            &env_lookup,
        );
        assert_eq!(shortened, "${KICAD10_3DMODEL_DIR}/Resistor_SMD.3dshapes/R_0603.step");

        // Plan rewrites ONLY the model filename atom and preserves offset/scale/rotate.
        let replacements: HashMap<String, String> = [(
            "parts/X.wrl".to_owned(),
            "${KICAD10_3DMODEL_DIR}/Resistor_SMD.3dshapes/R_0603.step".to_owned(),
        )]
        .into_iter()
        .collect();
        let plan = plan_migrate_3d_models(
            &board,
            &replacements,
            Some(&prj),
            Some(&prj),
            &search_dirs,
            &env_lookup,
        );
        assert_eq!(plan.models_updated, 1);
        assert_eq!(plan.rewrites.len(), 1);
        let rewritten_text = plan.rewrites[0].compact();
        assert!(rewritten_text.contains(
            r#"(model "${KICAD10_3DMODEL_DIR}/Resistor_SMD.3dshapes/R_0603.step" (offset (xyz 1 2 3)) (scale (xyz 1 1 1)) (rotate (xyz 0 0 90)))"#
        ));
        assert!(rewritten_text.contains(r#"(model "kicad-embed://X.wrl""#));

        // Per-footprint embedded model protection: F1 embeds X.wrl, F2 does not.
        // Only F2 is counted and rewritten; F1's valid embedded model is untouched.
        let per_fp_board = parse_pcb(
            r#"(kicad_pcb (version 20260206)
                (footprint "R:F1" (uuid "00000000-0000-0000-0000-000000000011")
                    (embedded_files (file (name "X.wrl") (type model) (data |AAAA|)))
                    (model "kicad-embed://X.wrl" (offset (xyz 0 0 0))))
                (footprint "R:F2" (uuid "00000000-0000-0000-0000-000000000012")
                    (model "kicad-embed://X.wrl" (offset (xyz 0 0 0)))))"#,
        );
        let per_fp_missing = collect_missing_wrl_models(
            &per_fp_board,
            Some(&prj),
            Some(&prj),
            &search_dirs,
            &env_lookup,
        );
        assert_eq!(per_fp_missing, vec![("kicad-embed://X.wrl".to_owned(), 1)]);
        let embed_repl: HashMap<String, String> = [(
            "kicad-embed://X.wrl".to_owned(),
            "${KICAD10_3DMODEL_DIR}/Resistor_SMD.3dshapes/R_0603.step".to_owned(),
        )]
        .into_iter()
        .collect();
        let per_fp_plan = plan_migrate_3d_models(
            &per_fp_board,
            &embed_repl,
            Some(&prj),
            Some(&prj),
            &search_dirs,
            &env_lookup,
        );
        assert_eq!(per_fp_plan.models_updated, 1);
        assert_eq!(per_fp_plan.rewrites.len(), 1);
        assert_eq!(per_fp_plan.rewrites[0].arg(0), "R:F2");

        // Duplicate candidate display disambiguation: /A/Parts.3dshapes/X.step vs /B/Parts.3dshapes/X.step.
        let dup_catalog = vec![
            CatalogEntry {
                abs_path: PathBuf::from("/A/Parts.3dshapes/X.step"),
                stem: "x".into(),
                parent: "Parts.3dshapes".into(),
            },
            CatalogEntry {
                abs_path: PathBuf::from("/B/Parts.3dshapes/X.step"),
                stem: "x".into(),
                parent: "Parts.3dshapes".into(),
            },
        ];
        let dup_cands = rank_candidates_for("Parts.3dshapes/X.wrl", &dup_catalog);
        assert_ne!(dup_cands[0].display, dup_cands[1].display);
        assert!(dup_cands[0].display.contains("/A/Parts.3dshapes/X.step"));
        assert!(dup_cands[1].display.contains("/B/Parts.3dshapes/X.step"));

        // Legacy KICAD6_3DMODEL_DIR and KISYS3DMOD fall back to KICAD10_3DMODEL_DIR (or default),
        // so valid old-version WRLs are NOT treated as missing.
        let legacy_board = parse_pcb(
            r#"(kicad_pcb (version 20260206)
                (footprint "R:Old" (uuid "00000000-0000-0000-0000-000000000021")
                    (model "${KICAD6_3DMODEL_DIR}/parts/Present.wrl" (offset (xyz 0 0 0)))
                    (model "${KISYS3DMOD}/parts/Present.wrl" (offset (xyz 0 0 0)))))"#,
        );
        let default_str = lib3d.to_string_lossy().into_owned();
        let empty_base = |_: &str| None;
        let default_env = |k: &str| resolve_3d_env_var(k, Some(&default_str), &empty_base);
        let default_dirs = collect_3d_search_dirs(Some(&prj), &[], &default_env);
        assert!(collect_missing_wrl_models(
            &legacy_board,
            Some(&prj),
            Some(&prj),
            &default_dirs,
            &default_env,
        )
        .is_empty());

        // BACKPLANE_KICAD_LIBRARY is excluded from shorten_3d_model_path prefixes.
        let bp_vars: HashMap<String, String> = [(
            "BACKPLANE_KICAD_LIBRARY".to_owned(),
            extra.to_string_lossy().into_owned(),
        )]
        .into_iter()
        .collect();
        let bp_env = |k: &str| bp_vars.get(k).cloned();
        let bp_short = shorten_3d_model_path(
            &extra.join("Custom.3dshapes").join("MyPart.stp"),
            Some(&prj),
            &bp_env,
        );
        assert!(!bp_short.contains("BACKPLANE_KICAD_LIBRARY"));

        // Fuzzy-only candidate (< 800) gets "(similar name)" and defaults to keep-existing in form.
        let fuzzy_cands = rank_candidates_for("Resistor_SMD.3dshapes/R_0604.wrl", &catalog);
        assert!(fuzzy_cands[0].score < 800 && fuzzy_cands[0].score > 0);
        assert!(fuzzy_cands[0].display.ends_with("(similar name)"));

        // Apply existence guard refuses if chosen STEP was deleted after opening.
        let vanished = tmp.join("vanished.step");
        let vanished_rows = vec![MissingWrlRow {
            original: "parts/X.wrl".into(),
            occurrences: 1,
            candidates: vec![
                MatchCandidate {
                    abs_path: Some(vanished),
                    display: "vanished.step".into(),
                    score: 1000,
                },
                MatchCandidate {
                    abs_path: None,
                    display: KEEP_EXISTING_OPTION.into(),
                    score: 0,
                },
            ],
        }];
        assert!(checked_selected_replacements(&vanished_rows, &[0], Some(&prj), &env_lookup).is_err());

        // Explicit KICAD9_3DMODEL_DIR=/old alongside KICAD_CLI=/runtime/bin/kicad-cli must NOT
        // pollute default_kicad10_3dmodel_dir; /old/X.step must shorten to ${KICAD9_3DMODEL_DIR}/X.step.
        let old9 = tmp.join("old9");
        let rt_root = tmp.join("runtime");
        let rt_3d = rt_root.join("share").join("kicad").join("3dmodels");
        std::fs::create_dir_all(&old9).unwrap();
        std::fs::create_dir_all(&rt_3d).unwrap();
        let old_x = old9.join("X.step");
        std::fs::write(&old_x, "ISO-10303-21;").unwrap();
        let fake_cli = rt_root.join("bin").join("kicad-cli");
        let rt_env = |k: &str| match k {
            "KICAD9_3DMODEL_DIR" => Some(old9.to_string_lossy().into_owned()),
            "KICAD_CLI" => Some(fake_cli.to_string_lossy().into_owned()),
            _ => None,
        };
        let discovered_default = default_kicad10_3dmodel_dir_for(
            crate::editors::symbol_browser::HostPlatform::Linux,
            &rt_env,
            &[],
        );
        assert_eq!(
            discovered_default.as_deref(),
            Some(rt_3d.to_string_lossy().as_ref())
        );
        let combined_env = |k: &str| resolve_3d_env_var(k, discovered_default.as_deref(), &rt_env);
        let old_rows = vec![MissingWrlRow {
            original: "X.wrl".into(),
            occurrences: 1,
            candidates: vec![
                MatchCandidate {
                    abs_path: Some(old_x),
                    display: "X.step".into(),
                    score: 800,
                },
                MatchCandidate {
                    abs_path: None,
                    display: KEEP_EXISTING_OPTION.into(),
                    score: 0,
                },
            ],
        }];
        let old_repl =
            checked_selected_replacements(&old_rows, &[0], Some(&prj), &combined_env).unwrap();
        assert_eq!(
            old_repl.get("X.wrl").map(String::as_str),
            Some("${KICAD9_3DMODEL_DIR}/X.step")
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
