//! KiCad API action manifests. Discovery never executes the code it finds.
use super::*;
use std::collections::BTreeMap;
use std::process::Command as Process;

#[derive(serde::Deserialize)]
struct Manifest {
    identifier: String,
    runtime: Runtime,
    actions: Vec<PluginAction>,
}
#[derive(serde::Deserialize)]
struct Runtime {
    r#type: String,
}
#[derive(serde::Deserialize)]
struct PluginAction {
    identifier: String,
    name: String,
    scopes: Vec<String>,
    entrypoint: PathBuf,
    #[serde(default)]
    args: Vec<String>,
}
#[derive(Clone)]
pub(super) struct Installed {
    pub(super) title: String,
    pub(super) entry: PathBuf,
    pub(super) python: bool,
    pub(super) args: Vec<String>,
}

fn user_root() -> Result<PathBuf, String> {
    let env = |key: &str| {
        std::env::var_os(key)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    let base = env("KICAD_DOCUMENTS_HOME")
        .or_else(|| {
            if cfg!(target_os = "linux") {
                env("XDG_DATA_HOME").or_else(|| env("HOME").map(|p| p.join(".local/share")))
            } else {
                env("USERPROFILE")
                    .or_else(|| env("HOME"))
                    .map(|p| p.join("Documents"))
            }
        })
        .ok_or("Cannot locate the KiCad documents folder")?;
    Ok(base.join("kicad").join("10.99"))
}

pub(super) fn roots() -> Result<Vec<PathBuf>, String> {
    let user = user_root()?;
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(root) = exe.parent().and_then(Path::parent)
    {
        dirs.push(root.join("share/kicad/plugins"));
        dirs.push(root.join("Resources/plugins"));
    }
    if cfg!(target_os = "linux") {
        dirs.extend([
            PathBuf::from("/usr/share/kicad/plugins"),
            PathBuf::from("/usr/local/share/kicad/plugins"),
        ]);
    }
    dirs.push(
        std::env::var_os("KICAD10_3RD_PARTY")
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| user.join("3rdparty")),
    );
    dirs.push(user.join("plugins"));
    Ok(dirs)
}

pub(super) fn discover(roots: Vec<PathBuf>, scope: &str) -> BTreeMap<String, Installed> {
    let mut available = BTreeMap::new();
    for root in roots {
        let mut pending = vec![root];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    pending.push(entry.path());
                    continue;
                }
                if !kind.is_file() || entry.file_name() != "plugin.json" {
                    continue;
                }
                let Ok(raw) = std::fs::read(entry.path()) else {
                    continue;
                };
                let Ok(manifest) = serde_json::from_slice::<Manifest>(&raw) else {
                    continue;
                };
                let python = match manifest.runtime.r#type.to_ascii_lowercase().as_str() {
                    "python" => true,
                    "exec" => false,
                    _ => continue,
                };
                let Ok(base) = dir.canonicalize() else {
                    continue;
                };
                if manifest.identifier.split('.').count() < 3 {
                    continue;
                }
                for action in manifest.actions {
                    if !action.scopes.iter().any(|s| s.eq_ignore_ascii_case(scope))
                        || action.identifier.is_empty()
                        || action.entrypoint.is_absolute()
                    {
                        continue;
                    }
                    let Ok(file) = base.join(action.entrypoint).canonicalize() else {
                        continue;
                    };
                    if !file.starts_with(&base) || !file.is_file() {
                        continue;
                    }
                    available.insert(
                        format!("api.plugin.{}.{}", manifest.identifier, action.identifier),
                        Installed {
                            title: action.name,
                            entry: file,
                            python,
                            args: action.args,
                        },
                    );
                }
            }
        }
    }
    available
}

impl KicadBloodPane {
    fn plugin_scope(&self) -> &'static str {
        match self.mode() {
            EditorMode::Schematic => "schematic",
            EditorMode::Pcb => "pcb",
            EditorMode::Symbol => "symbol",
            EditorMode::Footprint => "footprint",
            EditorMode::Project => "project_manager",
            _ => "",
        }
    }
    pub(super) fn refresh_plugins(
        &mut self,
        show: bool,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if show {
            let folder = user_root()?.join("plugins");
            std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
            cx.reveal_path(&folder);
            return Ok(());
        }
        let found = discover(roots()?, self.plugin_scope());
        let palette = &mut self.ui.command_palette;
        palette
            .commands
            .retain(|c| !c.id.starts_with("api.plugin."));
        for (id, p) in found {
            palette
                .commands
                .push(ui::CommandEntry::new(id, p.title, "Plugins", ""));
        }
        palette.open_scoped("api.plugin.");
        Ok(())
    }
    pub(super) fn invoke_plugin(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let plugin = discover(roots()?, self.plugin_scope())
            .remove(id)
            .ok_or("Refresh Plugins to see actions for this editor")?;
        let socket = self.ipc.socket_path().map(Path::to_owned);
        let prompt = window.prompt(
            gpui::PromptLevel::Warning,
            &format!("Run {}?", plugin.title),
            Some(&plugin.entry.display().to_string()),
            &["Run", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if prompt.await.unwrap_or(1) != 0 {
                return;
            }
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut command = if plugin.python {
                        let mut cmd = Process::new(if cfg!(windows) {
                            "python.exe"
                        } else {
                            "python3"
                        });
                        cmd.arg(&plugin.entry);
                        cmd
                    } else {
                        Process::new(&plugin.entry)
                    };
                    command
                        .args(plugin.args)
                        .current_dir(plugin.entry.parent().unwrap());
                    if let Some(socket) = socket {
                        let raw = socket.to_string_lossy();
                        command.env(
                            "KICAD_API_SOCKET",
                            raw.strip_prefix("ipc://").unwrap_or(&raw),
                        );
                    }
                    let exit = command.status().map_err(|e| e.to_string())?;
                    if exit.success() {
                        Ok(())
                    } else {
                        Err(format!("{} exited with {exit}", plugin.title))
                    }
                })
                .await;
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
    fn api_plugins_refresh_scopes_and_removed_paths() {
        let temp = tempfile::tempdir().unwrap();
        let plugin = temp.path().join("nested");
        std::fs::create_dir(&plugin).unwrap();
        std::fs::write(plugin.join("start.py"), "").unwrap();
        std::fs::write(temp.path().join("outside.py"), "").unwrap();
        std::fs::write(plugin.join("plugin.json"),r#"{"identifier":"org.example.tools","runtime":{"type":"python"},"actions":[{"identifier":"draw","name":"Draw","scopes":["PCB"],"entrypoint":"start.py","args":["a b"]},{"identifier":"skip","name":"Skip","scopes":["pcb"],"entrypoint":"../outside.py"}]}"#).unwrap();
        let scan = |mode| discover(vec![temp.path().to_owned()], mode);
        assert!(scan("schematic").is_empty());
        let actions = scan("pcb");
        assert_eq!(actions.len(), 1);
        assert_eq!(actions["api.plugin.org.example.tools.draw"].args, ["a b"]);
        std::fs::remove_file(plugin.join("start.py")).unwrap();
        assert!(scan("pcb").is_empty());
    }
}
