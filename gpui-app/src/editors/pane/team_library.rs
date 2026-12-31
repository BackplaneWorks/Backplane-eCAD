//! KiCad workspace library operations. Paths and member IDs come from the backend,
//! never from the free-form text in the chooser.
use super::{Ask, EditorMode, KicadBloodPane, find_blood_cli};
use crate::editors::sexpr::{self, Sexpr, atom, list, quote};
use gpui::Context;
use std::path::{Path, PathBuf};
#[path = "team_release.rs"]
mod release;
#[path = "team_transport.rs"]
mod transport;
use transport::{Backend, Msg, unique};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    CheckIn,
    Update,
    PartCheckIn,
    Revise,
    Cancel,
    Unlock,
    Transition,
    History,
    Assign,
    Upgrade,
    Release,
}
use self::Action::*;

#[derive(Clone, Debug, PartialEq)]
struct Source {
    name: String,
    root: PathBuf,
    locator: String,
    backend: String,
    prefix: String,
}

fn env(key: &str) -> Option<PathBuf> {
    std::env::var_os(key)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}
fn sources() -> Result<Vec<Source>, String> {
    let docs = env("KICAD_DOCUMENTS_HOME")
        .or_else(|| {
            if cfg!(target_os = "linux") {
                env("XDG_DATA_HOME").or_else(|| Some(env("HOME")?.join(".local/share")))
            } else {
                Some(
                    env("USERPROFILE")
                        .or_else(|| env("HOME"))?
                        .join("Documents"),
                )
            }
        })
        .ok_or("Cannot find the KiCad documents folder")?
        .join("kicad/10.99/team-libraries");
    let config = env("KICAD_CONFIG_HOME")
        .or_else(|| {
            if cfg!(windows) {
                Some(env("APPDATA")?.join("kicad"))
            } else if cfg!(target_os = "macos") {
                Some(env("HOME")?.join("Library/Preferences/kicad"))
            } else {
                Some(
                    env("XDG_CONFIG_HOME")
                        .or_else(|| Some(env("HOME")?.join(".config")))?
                        .join("kicad"),
                )
            }
        })
        .ok_or("Cannot find the KiCad settings folder")?;
    read_sources(
        &docs,
        &[
            docs.join("team-library-sources.json"),
            config.join("10.99/team_library_sources.json"),
        ],
    )
}
fn read_sources(docs: &Path, files: &[PathBuf]) -> Result<Vec<Source>, String> {
    let mut out = Vec::<Source>::new();
    for file in files {
        let data = match std::fs::read(file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{} — {e}", file.display())),
            Ok(d) => d,
        };
        let json: serde_json::Value =
            serde_json::from_slice(&data).map_err(|e| format!("{} — {e}", file.display()))?;
        for row in json["sources"]
            .as_array()
            .ok_or("Missing team library sources")?
        {
            let field = |key: &str| row[key].as_str().unwrap_or_default().to_owned();
            let name = field("name");
            let locator = field("locator");
            if name.is_empty()
                || name.contains(['/', '\\', ':'])
                || matches!(name.as_str(), "." | "..")
                || name.starts_with('.')
                || locator.is_empty()
                || field("backend").is_empty()
            {
                continue;
            }
            if locator.split_once("://").is_some_and(|(scheme, tail)| {
                let auth = tail.split('/').next().unwrap_or_default();
                auth.contains('@')
                    && (scheme != "ssh" || auth.split('@').next().unwrap_or_default().contains(':'))
            }) {
                continue;
            }
            if out.iter().any(|s| s.name.eq_ignore_ascii_case(&name)) {
                continue;
            }
            out.push(Source {
                root: docs.join(&name),
                name,
                locator,
                backend: field("backend"),
                prefix: field("prefix"),
            });
        }
    }
    if out.is_empty() {
        return Err("No team library sources are configured in KiCad".into());
    }
    Ok(out)
}
impl Source {
    fn open(&self) -> Result<Backend, String> {
        let exe = if self.backend == "org.kicad.mdw.git" {
            env("KICAD_MDW_GIT").or_else(|| {
                Some(
                    std::env::current_exe()
                        .ok()?
                        .parent()?
                        .join(format!("kicad-mdw-git{}", std::env::consts::EXE_SUFFIX)),
                )
            })
        } else {
            env("KICAD_MDW_BACKEND")
        }
        .filter(|p| p.is_absolute() && p.is_file())
        .ok_or_else(|| format!("Cannot find the {} workspace backend", self.backend))?;
        Backend::open(&exe, &self.root, &self.locator)
    }
    fn local(&self, member: &Msg) -> Result<String, String> {
        let root = self.root.canonicalize().map_err(|e| e.to_string())?;
        let file = root
            .join(member.text(5))
            .canonicalize()
            .map_err(|e| e.to_string())?;
        if !file.starts_with(root) || !file.is_file() {
            return Err("Member file outside this workspace".into());
        }
        file.into_os_string()
            .into_string()
            .map_err(|_| "Invalid member path".into())
    }
}
#[derive(Clone, Debug, PartialEq)]
struct Target {
    file: PathBuf,
    uuid: String,
    lib_id: String,
}
#[derive(Clone, Debug, PartialEq)]
enum Step {
    Choose(Vec<Source>),
    Start(Source),
    Member(Source, Vec<Msg>),
    Selected(Source, Msg),
    Change(Source, Msg, Vec<Msg>),
    Comment(Source, Vec<Msg>, String),
    Confirm(Source, Vec<Msg>, String, String),
    Parts(Vec<Msg>, String),
    Restore(Source, Msg, std::sync::Arc<String>),
    ReleaseComment(Source, Msg, std::sync::Arc<String>),
    Publish(Source, Msg, std::sync::Arc<String>, String),
    Report,
}
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Question {
    pub(super) title: String,
    pub(super) choices: Vec<String>,
    action: Action,
    step: Step,
    target: Option<Target>,
}
impl Question {
    fn show(mut self, title: impl Into<String>, choices: Vec<String>, step: Step) -> Self {
        self.title = title.into();
        self.choices = choices;
        self.step = step;
        self
    }
    fn advance(self) -> Result<Self, String> {
        match self.step.clone() {
            Step::Start(src) => {
                if self.action == Update {
                    return Ok(self.show(
                        format!("Update team libraries in {}?", src.name),
                        vec!["Cancel".into(), "Update".into()],
                        Step::Confirm(src, vec![], String::new(), String::new()),
                    ));
                }
                let mut client = src.open()?;
                let mut members = vec![];
                let mut labels = vec![];
                if matches!(self.action, CheckIn | PartCheckIn) {
                    for change in client.pages(
                        "ListLocalChangesRequest",
                        src.root.to_str().ok_or("Invalid workspace path")?,
                    )? {
                        let id = change.sub(1).text(1);
                        if id.is_empty() {
                            return Err("Local change has no member ID".into());
                        }
                        labels.push(format!("{} — {}", change.text(6), change.text(3)));
                        members.push(
                            Msg::new()
                                .bytes(1, id)
                                .bytes(3, change.text(3))
                                .bytes(5, change.text(6)),
                        );
                    }
                    if members.is_empty() {
                        return Err("No local library changes".into());
                    }
                    if self.action == CheckIn {
                        return Ok(self.show(
                            format!("Check in {} changes — {}", members.len(), labels.join(", ")),
                            vec![],
                            Step::Comment(src, members, String::new()),
                        ));
                    }
                } else {
                    for lib in client
                        .call("ListSharedLibrariesRequest", Msg::new())?
                        .all(1)
                    {
                        if self.action == Upgrade {
                            if lib.num(3) == 1 && lib.text(4).ends_with(".kicad_sym") {
                                labels.push(format!("{} — {}", lib.text(2), lib.text(4)));
                                members.push(
                                    Msg::new()
                                        .bytes(1, lib.text(1))
                                        .bytes(3, lib.text(2))
                                        .bytes(5, lib.text(4)),
                                );
                            }
                            continue;
                        }
                        for member in client.pages("ListMembersRequest", &lib.text(1))? {
                            if let Some(target) = &self.target {
                                if lib.num(3) != 1
                                    || format!("{}{}:{}", src.prefix, lib.text(2), member.text(3))
                                        != target.lib_id
                                {
                                    continue;
                                }
                            }
                            labels.push(format!(
                                "{} — {} [{}]",
                                lib.text(2),
                                member.text(3),
                                member.text(7)
                            ));
                            members.push(member);
                        }
                    }
                }
                if members.is_empty() {
                    return Err("No matching library members".into());
                }
                Ok(self.show(
                    "Choose a team library member",
                    labels,
                    Step::Member(src, members),
                ))
            }
            Step::Selected(src, m) => {
                let id = m.text(1);
                if id.is_empty() {
                    return Err("Missing member ID".into());
                }
                let name = m.text(3);
                match self.action {
                    Upgrade => Ok(self.show(
                        format!(
                            "Upgrade {name} and check it in? Older versions may no longer read it."
                        ),
                        vec!["Cancel".into(), "Upgrade".into()],
                        Step::Confirm(src, vec![m], String::new(), String::new()),
                    )),
                    History => {
                        let rows = src.open()?.pages("GetRevisionHistoryRequest", &id)?;
                        if rows.is_empty() {
                            return Err(format!("No released revisions for {name}"));
                        }
                        Ok(self.show(
                            format!("Revision history — {name}"),
                            rows.iter()
                                .map(|r| {
                                    format!(
                                        "{} [{}] — {} — {}",
                                        r.text(2),
                                        r.text(1),
                                        r.text(6),
                                        r.text(8)
                                    )
                                })
                                .collect(),
                            Step::Report,
                        ))
                    }
                    Assign => {
                        let item = Msg::new()
                            .bytes(1, id)
                            .bytes(2, m.text(5))
                            .bytes(3, &src.locator);
                        let parts = src
                            .open()?
                            .call("ResolvePartsRequest", Msg::new().nested(1, item))?
                            .sub(1)
                            .all(2);
                        if parts.is_empty() {
                            return Err(format!("No workspace parts use {name}"));
                        }
                        Ok(self.show(
                            "Assign Part",
                            parts
                                .iter()
                                .map(|p| {
                                    format!(
                                        "{} [{}] — {} — {}",
                                        p.text(2),
                                        p.text(6),
                                        p.text(3),
                                        p.text(1)
                                    )
                                })
                                .collect(),
                            Step::Parts(parts, src.locator),
                        ))
                    }
                    Transition => {
                        let rows = src
                            .open()?
                            .call(
                                "GetAvailableTransitionsRequest",
                                Msg::new().bytes(1, id).bytes(2, m.text(6)),
                            )?
                            .all(1);
                        if rows.is_empty() {
                            return Err(format!("No available transitions for {name}"));
                        }
                        Ok(self.show(
                            format!("Change lifecycle state — {name}"),
                            rows.iter()
                                .map(|r| format!("{} [{}]", r.text(2), r.text(1)))
                                .collect(),
                            Step::Change(src, m, rows),
                        ))
                    }
                    Release => {
                        let original =
                            std::fs::read_to_string(src.local(&m)?).map_err(|e| e.to_string())?;
                        Ok(self.show(
                            format!("Release comment for {name}"),
                            vec![],
                            Step::ReleaseComment(src, m, original.into()),
                        ))
                    }
                    PartCheckIn => Ok(self.show(
                        format!("Check-in comment for {name}"),
                        vec![],
                        Step::Comment(src, vec![m], String::new()),
                    )),
                    op => {
                        let label = match op {
                            Revise => "Revise",
                            Cancel => {
                                if m.text(6).is_empty() {
                                    return Err("No released revision to restore. Use Release Team Part Claim to keep local changes.".into());
                                }
                                let original = std::fs::read_to_string(src.local(&m)?)
                                    .map_err(|e| e.to_string())?;
                                return Ok(self.show(format!("Restore {name} to revision {}? This discards saved edits to this part.",m.text(7)),vec!["Cancel".into(),"Restore".into()],Step::Restore(src,m,original.into())));
                            }
                            Unlock => "Release claim on",
                            _ => return Err("Invalid member operation".into()),
                        };
                        Ok(self.show(
                            format!("{label} {name}?"),
                            vec!["Cancel".into(), label.into()],
                            Step::Confirm(src, vec![m], String::new(), String::new()),
                        ))
                    }
                }
            }
            Step::Publish(src, item, original, comment) => {
                let message = release::publish(&src, &item, &comment, &original)?;
                Ok(self.show(message, vec![], Step::Report))
            }
            Step::Restore(src, item, original) => {
                restore(&src, &item, &original)?;
                Ok(self.show(
                    format!("Restored {} and released its claim", item.text(3)),
                    vec![],
                    Step::Report,
                ))
            }
            Step::Confirm(src, items, state, comment) => {
                let message = execute(self.action, &src, &items, &state, &comment)?;
                Ok(self.show(message, vec![], Step::Report))
            }
            _ => Err("Invalid team library step".into()),
        }
    }
}

// Older library writers put hide inside effects and omit these defaults.
// Only pin order is immaterial here. Keep each complete pin, even duplicates.
fn comparable_symbols(text: &str) -> Result<Vec<String>, String> {
    fn normalize(node: &mut Sexpr) {
        if node.key() == "property" {
            if let Some(effects) = node.get_mut("effects") {
                if let Some(i) = effects.items().iter().position(|f| f.key() == "hide") {
                    let hide = effects.items_mut().remove(i);
                    node.items_mut().push(hide);
                }
            }
            node.items_mut().retain(|f| {
                !matches!(f.key(), "show_name" | "do_not_autoplace") || f.arg(0) != "no"
            });
            if let Some(fields) = node.items_mut().get_mut(3..) {
                fields.sort_by_key(|f| f.key().to_owned());
            }
        }
        if node.key() == "symbol" {
            node.items_mut().retain(|f| {
                !(f.key() == "in_pos_files" && f.arg(0) == "yes"
                    || f.key() == "duplicate_pin_numbers_are_jumpers" && f.arg(0) == "no")
            });
            for child in node.items_mut() {
                normalize(child)
            }
            node.items_mut().sort_by_cached_key(|f| {
                if f.key() == "pin" {
                    Some(f.compact())
                } else {
                    None
                }
            });
        }
    }
    let tree = sexpr::parse(text).map_err(|e| e.to_string())?;
    if tree.key() != "kicad_symbol_lib" {
        return Err("Invalid symbol library".into());
    }
    let mut rows = vec![];
    for mut sym in tree.all("symbol").cloned() {
        normalize(&mut sym);
        rows.push(sym.compact());
    }
    rows.sort();
    if rows.is_empty() {
        return Err("No symbols in library".into());
    }
    Ok(rows)
}

fn stage_upgrade(input: &Path, output: &Path) -> Result<(), String> {
    let cli = find_blood_cli().ok_or("Cannot find the Backplane-eCAD command")?;
    let run = |args: &[&str], first: &Path, second: &Path| {
        let result = std::process::Command::new(&cli)
            .env_remove("BLOOD_KICAD_BRIDGE")
            .args(args)
            .arg(first)
            .arg(second)
            .output()
            .map_err(|e| e.to_string())?;
        if args[1] == "diff" && result.status.code() == Some(5) {
            let read = |p: &Path| {
                comparable_symbols(&std::fs::read_to_string(p).map_err(|e| e.to_string())?)
            };
            return if read(first)? == read(second)? {
                Ok(())
            } else {
                Err("Upgrade would change symbol contents".into())
            };
        }
        if !result.status.success() {
            return Err(format!(
                "Library {} failed — {} {}",
                args[1],
                String::from_utf8_lossy(&result.stderr),
                String::from_utf8_lossy(&result.stdout)
            ));
        }
        Ok(())
    };
    run(&["sym", "upgrade", "--force", "-o"], output, input)?;
    run(&["sym", "diff", "--exit-code-only"], input, output)
}
fn upgrade(src: &Source, item: &Msg, backend: &mut Backend) -> Result<String, String> {
    let input = PathBuf::from(src.local(item)?);
    let root = src.root.to_str().ok_or("Invalid workspace path")?;
    let rel = item.text(5);
    if backend
        .pages("ListLocalChangesRequest", root)?
        .iter()
        .any(|c| c.text(6) == rel || c.text(9) == rel)
    {
        return Err("Check in existing edits before upgrading this library".into());
    }
    let io = |e: std::io::Error| e.to_string();
    let original = std::fs::read(&input).map_err(io)?;
    let stage = tempfile::tempdir().map_err(io)?;
    let output = stage.path().join("upgrade.kicad_sym");
    stage_upgrade(&input, &output)?;
    let upgraded = std::fs::read(&output).map_err(io)?;
    if upgraded == original {
        return Ok("The library already uses the current format".into());
    }
    // KiCad Git validates the exact blob against the bytes it adopts.
    if src.backend != "org.kicad.mdw.git" {
        return Err("This upgrade requires a Git team library".into());
    }
    let hash = std::process::Command::new("git")
        .args(["hash-object", "--no-filters", "--"])
        .arg(&output)
        .output()
        .map_err(io)?;
    let digest = String::from_utf8_lossy(&hash.stdout);
    if !hash.status.success() || digest.trim().len() != 40 {
        return Err("Cannot identify the upgraded Git blob".into());
    }
    replace_library(&input, &original, &upgraded)?;
    let request = Msg::new()
        .bytes(1, root)
        .bytes(3, format!("Upgrade {} symbol library format", item.text(3)))
        .bytes(4, unique())
        .nested(5, Msg::new().bytes(1, rel).bytes(2, digest.trim()))
        .number(6, 1);
    let result = backend
        .call("CheckInSharedLibraryRequest", request)
        .and_then(|r| {
            if let Some(skip) = r.all(4).first() {
                return Err(skip.text(2));
            }
            if let Some(failed) = r.all(1).iter().find(|m| m.sub(7).num(1) > 1) {
                return Err(failed.sub(7).text(2));
            }
            if r.sub(2).text(1).is_empty() {
                return Err("No upgraded workspace snapshot returned".into());
            }
            Ok(format!("Upgraded {}", item.text(3)))
        });
    if let Err(e) = &result
        && let Err(restore) = replace_library(&input, &upgraded, &original)
    {
        return Err(format!(
            "{e}. Could not restore the original file — {restore}"
        ));
    }
    result
}
fn replace_library(input: &Path, expected: &[u8], bytes: &[u8]) -> Result<(), String> {
    let io = |e: std::io::Error| e.to_string();
    use std::io::Write;
    let mut temp =
        tempfile::NamedTempFile::new_in(input.parent().ok_or("Invalid library location")?)
            .map_err(io)?;
    temp.write_all(bytes).map_err(io)?;
    temp.as_file()
        .set_permissions(std::fs::metadata(&input).map_err(io)?.permissions())
        .map_err(io)?;
    temp.as_file().sync_all().map_err(io)?;
    if std::fs::read(&input).map_err(io)? != expected {
        return Err("The library changed on disk".into());
    }
    temp.persist(&input).map_err(|e| e.to_string())?;
    Ok(())
}

fn restored_text(original: &str, release: &str, name: &str) -> Result<String, String> {
    let mut live = sexpr::parse(original).map_err(|e| e.to_string())?;
    let saved = sexpr::parse(release).map_err(|e| e.to_string())?;
    if live.key() != saved.key() {
        return Err("Release file type changed".into());
    }
    if live.key() == "footprint" && live.arg(0) == name && saved.arg(0) == name {
        return Ok(release.to_owned());
    }
    if live.key() != "kicad_symbol_lib" {
        return Err("Unexpected library type".into());
    }
    let select = |tree: &Sexpr| -> Result<usize, String> {
        let mut matches = tree
            .items()
            .iter()
            .enumerate()
            .filter(|(_, n)| n.key() == "symbol" && n.arg(0) == name);
        let (i, _) = matches.next().ok_or("Symbol missing from library")?;
        if matches.next().is_some() {
            return Err("Duplicate symbol name".into());
        }
        Ok(i)
    };
    let i = select(&live)?;
    let symbol = &saved.items()[select(&saved)?];
    if live.items()[i] == *symbol {
        return Ok(original.to_owned());
    }
    live.items_mut()[i] = symbol.clone();
    Ok(live.to_file())
}
fn restore(src: &Source, item: &Msg, original: &str) -> Result<(), String> {
    let mut client = src.open()?;
    let req = Msg::new().bytes(1, item.text(1));
    let lock = client.call("GetLockInfoRequest", req.clone())?.sub(1);
    if lock.num(5) != 1 {
        return Err("This part is no longer checked out by you".into());
    }
    let io = |e: std::io::Error| e.to_string();
    let dir = tempfile::tempdir().map_err(io)?;
    let dest = dir.path().join("released");
    let reply = client.call(
        "DownloadRevisionRequest",
        req.clone()
            .bytes(2, item.text(6))
            .bytes(3, dest.to_str().ok_or("Invalid temporary directory")?),
    )?;
    if item.text(6).is_empty() || reply.sub(1).text(1) != item.text(6) {
        return Err("Released revision changed".into());
    }
    let released = std::fs::read_to_string(dest).map_err(io)?;
    let new = restored_text(original, &released, &item.text(3))?;
    let input = PathBuf::from(src.local(item)?);
    if new != original {
        replace_library(&input, original.as_bytes(), new.as_bytes())?;
    }
    if std::fs::read(&input).map_err(io)? != new.as_bytes() {
        return Err("Library changed during restore. Claim kept.".into());
    }
    client
        .call("UnlockRequest", req.bytes(3, unique()).nested(5, lock))
        .map_err(|e| format!("Restored the revision but could not release the claim — {e}"))?;
    Ok(())
}

fn execute(
    op: Action,
    src: &Source,
    items: &[Msg],
    state: &str,
    comment: &str,
) -> Result<String, String> {
    let root = src.root.to_str().ok_or("Invalid workspace path")?;
    let mut client = src.open()?;
    if op == Update {
        let payload = Msg::new().bytes(1, root).bytes(3, unique());
        if !src.root.exists() {
            let reply = client.call("MaterializeSharedLibrariesRequest", payload)?;
            return Ok(format!(
                "Created {} with {} libraries",
                src.name,
                reply.all(2).len()
            ));
        }
        let reply = client.call("UpdateSharedLibrariesRequest", payload)?;
        let conflicts = reply.all(3);
        if !conflicts.is_empty() {
            return Err(format!(
                "Resolve library conflicts in {}",
                conflicts
                    .iter()
                    .map(|c| c.text(5))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        return Ok(format!(
            "Updated {} — {} changes",
            src.name,
            reply.all(2).len()
        ));
    }
    let item = items.first().ok_or("No member selected")?;
    let id = item.text(1);
    if id.is_empty() {
        return Err("No member ID".into());
    }
    if op == Upgrade {
        return upgrade(src, item, &mut client);
    }
    let req = Msg::new().bytes(1, id);
    match op {
        CheckIn | PartCheckIn => {
            let mut req = Msg::new()
                .bytes(1, root)
                .bytes(3, comment)
                .bytes(4, unique());
            for m in items {
                req = req.bytes(2, m.text(1));
            }
            let resp = client.call("CheckInSharedLibraryRequest", req)?;
            let results = resp.all(1);
            let mut errors = resp
                .all(4)
                .iter()
                .map(|e| format!("{} — {}", e.text(1), e.text(2)))
                .collect::<Vec<_>>();
            for r in &results {
                if !matches!(r.num(4), 1 | 2) || r.sub(7).num(1) > 1 {
                    errors.push(format!("{} — {}", r.text(2), r.sub(7).text(2)))
                }
            }
            if !errors.is_empty() {
                return Err(errors.join(", "));
            }
            let applied = results.iter().filter(|m| m.num(4) == 1).count();
            Ok(format!(
                "Checked in {applied} members, {} pending approval",
                results.len() - applied
            ))
        }
        Revise => {
            client.call(
                "CheckoutRequest",
                req.bytes(2, src.local(item)?)
                    .number(3, 1)
                    .bytes(4, unique()),
            )?;
            Ok(format!("Checked out {}", item.text(3)))
        }
        Unlock => {
            client.call("UnlockRequest", req.bytes(3, unique()))?;
            Ok(format!("Released claim on {}", item.text(3)))
        }
        Transition => {
            let reply = client.call(
                "TransitionLifecycleRequest",
                req.bytes(2, item.text(6))
                    .bytes(3, state)
                    .bytes(4, comment)
                    .bytes(5, unique()),
            )?;
            match reply.num(1) {
                1 => Ok(format!("Changed {} to {state}", item.text(3))),
                2 => Ok("Lifecycle change pending approval".into()),
                _ => Err("Unconfirmed lifecycle change".into()),
            }
        }
        _ => Err("Invalid team library operation".into()),
    }
}

fn linked(symbol: &Sexpr, source: &str, part: &Msg) -> Result<Sexpr, String> {
    if source.is_empty() || part.text(1).is_empty() {
        return Err("Invalid workspace part".into());
    }
    let value = [source.to_owned(), part.text(1), part.text(5)]
        .map(|s| s.replace('%', "%25").replace('|', "%7C"))
        .join("|");
    let mut s = symbol.clone();
    if let Some(field) = s
        .items_mut()
        .iter_mut()
        .find(|p| p.key() == "property" && p.arg(0) == "MDW_Part")
    {
        *field
            .items_mut()
            .get_mut(2)
            .ok_or("Invalid MDW_Part field")? = quote(&value);
    } else {
        let at = s.get("at").cloned().ok_or("Missing symbol position")?;
        let size = list("size", [atom("1.27"), atom("1.27")]);
        let effects = list(
            "effects",
            [list("font", [size]), list("hide", [atom("yes")])],
        );
        s.items_mut().push(list(
            "property",
            [quote("MDW_Part"), quote(&value), at, effects],
        ));
    }
    Ok(s)
}
impl KicadBloodPane {
    fn part_target(&mut self) -> Result<Target, String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Select one schematic symbol".into());
        }
        let sheet = self.sheet()?;
        let ids = sheet.tools.ordered();
        if ids.len() != 1 || sheet.tools.busy() {
            return Err("Select one schematic symbol".into());
        }
        let uuid = sheet.doc.uuid(ids[0])?;
        let tree = sexpr::parse(&sheet.doc.text()?).map_err(|e| e.to_string())?;
        let lib_id = tree
            .all("symbol")
            .find(|s| s.get("uuid").is_some_and(|u| u.arg(0) == uuid))
            .and_then(|s| s.get("lib_id"))
            .ok_or("Select one schematic symbol")?
            .arg(0);
        Ok(Target {
            file: sheet.doc.path().to_owned(),
            uuid,
            lib_id,
        })
    }
    pub(super) fn team_begin(&mut self, action: Action) -> Result<(), String> {
        let target = if action == Assign {
            Some(self.part_target()?)
        } else {
            None
        };
        let rows = sources()?;
        let q = Question {
            title: "Choose a team library source".into(),
            choices: rows.iter().map(|s| s.name.clone()).collect(),
            step: Step::Choose(rows),
            action,
            target,
        };
        self.ask(Ask::Team(Box::new(q)), "");
        Ok(())
    }
    pub(super) fn team_answer(
        &mut self,
        mut q: Question,
        value: String,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let index = || {
            q.choices
                .iter()
                .position(|s| s == &value)
                .ok_or("Choose a listed item")
        };
        match q.step.clone() {
            Step::Choose(rows) => q.step = Step::Start(rows[index()?].clone()),
            Step::Member(src, rows) => q.step = Step::Selected(src, rows[index()?].clone()),
            Step::Change(src, m, rows) => {
                let state = rows[index()?].text(1);
                let next = q.show(
                    format!("Comment for {state}"),
                    vec![],
                    Step::Comment(src, vec![m], state),
                );
                self.ask(Ask::Team(Box::new(next)), "");
                return Ok(());
            }
            Step::Comment(src, rows, state) => {
                if value.trim().is_empty() {
                    return Err("Enter a comment".into());
                }
                let title = format!("Submit {} changes to {}? {value}", rows.len(), src.name);
                let next = q.show(
                    title,
                    vec!["Cancel".into(), "Submit".into()],
                    Step::Confirm(src, rows, state, value),
                );
                self.ask(Ask::Team(Box::new(next)), "");
                return Ok(());
            }
            Step::ReleaseComment(src, item, original) => {
                if value.trim().is_empty() {
                    return Err("Enter a release comment".into());
                }
                let next = q.show(
                    format!("Publish {} to {}? {value}", item.text(3), src.name),
                    vec!["Cancel".into(), "Publish".into()],
                    Step::Publish(src, item, original, value),
                );
                self.ask(Ask::Team(Box::new(next)), "");
                return Ok(());
            }
            Step::Publish(ref source, ..)
            | Step::Restore(ref source, ..)
            | Step::Confirm(ref source, ..) => {
                if index()? == 0 {
                    return Ok(());
                }
                if self.open_libraries().any(|l| {
                    let editor = l.read(cx);
                    editor.doc.path.starts_with(&source.root) && (editor.dirty() || editor.busy())
                }) {
                    return Err("Save or revert changes in the team library first".into());
                }
            }
            Step::Report => return Ok(()),
            Step::Parts(rows, source) => {
                let _turn = crate::engine::person_turn();
                let target = self.part_target()?;
                if Some(&target) != q.target.as_ref() {
                    return Err("The selected symbol changed".into());
                }
                let part = &rows[index()?];
                let sheets = self.sheets_now()?;
                let reference = |s: &Sexpr| {
                    s.all("property")
                        .find(|p| p.arg(0) == "Reference")
                        .map(|p| p.arg(1))
                        .unwrap_or_default()
                };
                let selected = |s: &Sexpr| s.get("uuid").is_some_and(|u| u.arg(0) == target.uuid);
                let symbol = sheets
                    .iter()
                    .find(|(f, _)| *f == target.file)
                    .and_then(|(_, tree)| tree.all("symbol").find(|s| selected(s)))
                    .ok_or("Missing symbol")?;
                let name = reference(symbol);
                let mut edits = std::collections::BTreeMap::new();
                for (file, tree) in &sheets {
                    for s in tree.all("symbol") {
                        if (*file == target.file && selected(s))
                            || (!name.is_empty()
                                && !name.ends_with('?')
                                && reference(s) == name
                                && s.get("lib_id").is_some_and(|l| l.arg(0) == target.lib_id)
                                && s.get("unit") != symbol.get("unit"))
                        {
                            edits
                                .entry(file.clone())
                                .or_insert_with(Vec::new)
                                .push(linked(s, &source, part)?);
                        }
                    }
                }
                return self.on_sheets(&edits.keys().cloned().collect::<Vec<_>>(), |file, doc| {
                    doc.rewrite("Assign Part", &edits[file])
                });
            }
            _ => return Err("Invalid team library selection".into()),
        }
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { q.advance() })
                .await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(next) if next.choices.is_empty() && matches!(next.step, Step::Report) => {
                        this.message = Some(next.title)
                    }
                    Ok(next) if this.prompt.is_none() => this.ask(Ask::Team(Box::new(next)), ""),
                    Ok(_) => {
                        this.message = Some(
                            "Another prompt is open. Choose the library operation again.".into(),
                        )
                    }
                    Err(e) => this.message = Some(e),
                }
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
    #[test]
    fn team_library_restore_only_selected_member() {
        let live = "(kicad_symbol_lib (symbol A (pin input)) (symbol B (pin output)))";
        let released = "(kicad_symbol_lib (symbol A (pin passive)) (symbol B (pin input)))";
        let actual = restored_text(live, released, "A").unwrap();
        assert_eq!(
            sexpr::parse(&actual).unwrap(),
            sexpr::parse("(kicad_symbol_lib (symbol A (pin passive)) (symbol B (pin output)))")
                .unwrap()
        );
        assert!(restored_text(live, released, "C").is_err());
        assert!(restored_text(live, "(kicad_symbol_lib (symbol A) (symbol A))", "A").is_err());
    }
    #[test]
    fn team_library_upgrade_detects_changed_pin() {
        let a = "(kicad_symbol_lib (symbol A (pin input line (number 1)) (pin output line (number 2))))";
        let b = "(kicad_symbol_lib (symbol A (in_pos_files yes) (pin output line (number 2)) (pin input line (number 1))))";
        assert_eq!(
            comparable_symbols(a).unwrap(),
            comparable_symbols(b).unwrap()
        );
        assert_ne!(
            comparable_symbols(a).unwrap(),
            comparable_symbols(&b.replace("output", "input")).unwrap()
        );
    }
    #[test]
    fn team_library_source_scopes_and_paths() {
        let dir = tempfile::tempdir().unwrap();
        let site = dir.path().join("team-library-sources.json");
        let user = dir.path().join("team_library_sources.json");
        std::fs::write(
            &site,
            r#"{"sources":[{"name":"Parts","locator":"site","backend":"org.kicad.mdw.git"}]}"#,
        )
        .unwrap();
        std::fs::write(
            &user,
            r#"{"sources":[
            {"name":"Parts","locator":"other","backend":"org.kicad.mdw.git"},
            {"name":"../elsewhere","locator":"external","backend":"org.kicad.mdw.git"},
            {"name":"Personal","locator":"user","prefix":"p_","backend":"org.kicad.mdw.git"}
        ]}"#,
        )
        .unwrap();
        let sources = read_sources(dir.path(), &[site, user]).unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].locator, "site");
        assert_eq!(sources[1].prefix, "p_");
        std::fs::create_dir(&sources[0].root).unwrap();
        assert!(
            sources[0]
                .local(&Msg::new().bytes(5, "../team_library_sources.json"))
                .is_err()
        );
    }

    #[test]
    fn team_library_assignment_preserves_other_fields() {
        let symbol =
            sexpr::parse(r#"(symbol (lib_id "Fixture:One") (at 4 5 0) (property "Value" "One"))"#)
                .unwrap();
        let part = Msg::new().bytes(1, "P|2").bytes(5, "R%3");
        let first = linked(&symbol, "workspace%", &part).unwrap();
        let second = linked(&first, "workspace%", &part).unwrap();
        assert_eq!(first, second);
        let fields: Vec<_> = second.all("property").collect();
        assert_eq!(fields.len(), 2);
        assert_eq!(fields[0].arg(1), "One");
        assert_eq!(fields[1].arg(1), "workspace%25|P%7C2|R%253");
        assert_eq!(fields[1].at(&["effects", "hide"]).unwrap().arg(0), "yes");
    }
    #[test]
    #[ignore = "requires released Git backend and local fixture"]
    fn team_library_format_upgrade() {
        let helper = PathBuf::from(std::env::var_os("KICAD_MDW_GIT").unwrap());
        // KiCad.app keeps it elsewhere.
        let fixture = ["../share/kicad", "../SharedSupport"]
            .map(|share| helper.parent().unwrap().join(share).join("template/Edgeberry_Cartridge/Edgeberry.kicad_sym"))
            .into_iter()
            .find(|f| f.is_file())
            .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("seed");
        let remote = temp.path().join("origin.git");
        let git = |args: &[&str]| {
            assert!(
                std::process::Command::new("git")
                    .current_dir(temp.path())
                    .args(args)
                    .status()
                    .unwrap()
                    .success()
            )
        };
        git(&["init", "-q", "-b", "main", "seed"]);
        std::fs::copy(&fixture, repo.join("Edgeberry.kicad_sym")).unwrap();
        git(&["-C", "seed", "add", "Edgeberry.kicad_sym"]);
        git(&[
            "-C",
            "seed",
            "-c",
            "user.name=Alex",
            "-c",
            "user.email=person@example.com",
            "commit",
            "-qm",
            "Initial library",
        ]);
        git(&["clone", "-q", "--bare", "seed", "origin.git"]);
        let src = Source {
            name: "Parts".into(),
            root: temp.path().join("Parts"),
            locator: remote.to_str().unwrap().into(),
            backend: "org.kicad.mdw.git".into(),
            prefix: String::new(),
        };
        execute(Update, &src, &[], "", "").unwrap();
        let start = Question {
            title: String::new(),
            choices: vec![],
            action: Upgrade,
            step: Step::Start(src.clone()),
            target: None,
        };
        let Step::Member(_, members) = start.advance().unwrap().step else {
            panic!("missing library")
        };
        let result = execute(Upgrade, &src, &members, "", "").unwrap();
        assert!(result.starts_with("Upgraded"), "{result}");
        let mut other = src.clone();
        other.root = temp.path().join("Second copy");
        execute(Update, &other, &[], "", "").unwrap();
        let read = |s: &Source| std::fs::read(s.root.join("Edgeberry.kicad_sym")).unwrap();
        assert_eq!(read(&src), read(&other));
        assert_ne!(read(&src), std::fs::read(fixture).unwrap());
        let parts = src
            .open()
            .unwrap()
            .pages("ListMembersRequest", &members[0].text(1))
            .unwrap();
        let part = &parts[0];
        let owned = || {
            src.open()
                .unwrap()
                .call("GetLockInfoRequest", Msg::new().bytes(1, part.text(1)))
                .unwrap()
                .sub(1)
                .num(5)
        };
        execute(Revise, &src, &parts, "", "").unwrap();
        assert_eq!(owned(), 1);
        execute(Unlock, &src, &parts, "", "").unwrap();
        assert_eq!(owned(), 0);
        execute(Revise, &src, &parts, "", "").unwrap();
        let original = String::from_utf8(read(&src)).unwrap();
        assert!(
            release::publish(&src, part, "Initial release", &original)
                .unwrap()
                .starts_with("Released")
        );
        assert_eq!(owned(), 0);
        let history = src
            .open()
            .unwrap()
            .pages("GetRevisionHistoryRequest", &part.text(1))
            .unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].text(8), "Initial release");
        let published = src
            .open()
            .unwrap()
            .pages("ListMembersRequest", &members[0].text(1))
            .unwrap();
        assert_eq!(published[0].text(6), history[0].text(1));
        execute(Revise, &src, &published, "", "").unwrap();
        restore(&src, &published[0], &original).unwrap();
        assert_eq!(owned(), 0);
    }

    #[test]
    #[ignore = "requires released Git backend and local fixture"]
    fn team_library_update_and_history() {
        let temp = tempfile::tempdir().unwrap();
        let fixture = PathBuf::from(std::env::var_os("KICAD_MDW_FIXTURE").unwrap());
        let src = Source {
            name: "Fixture".into(),
            root: temp.path().join("Team copy"),
            locator: fixture
                .parent()
                .unwrap()
                .join("remote.git")
                .to_string_lossy()
                .into_owned(),
            backend: "org.kicad.mdw.git".into(),
            prefix: String::new(),
        };
        assert!(
            execute(Update, &src, &[], "", "")
                .unwrap()
                .starts_with("Created")
        );
        assert!(src.root.join("Fixture.kicad_sym").is_file());
        assert!(
            execute(Update, &src, &[], "", "")
                .unwrap()
                .ends_with("0 changes")
        );
        let start = Question {
            title: String::new(),
            choices: vec![],
            action: History,
            step: Step::Start(src.clone()),
            target: None,
        };
        let next = start.advance().unwrap();
        let Step::Member(_, members) = next.step.clone() else {
            panic!("missing members")
        };
        assert!(!members.is_empty());
        let history = next
            .show("", vec![], Step::Selected(src, members[0].clone()))
            .advance()
            .unwrap_err();
        assert!(history.starts_with("No released revisions"), "{history}");
    }
}
