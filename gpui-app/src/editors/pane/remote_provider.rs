//! KiCad remote provider v1 envelopes and inline transfers.
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use url::Url;

const LIMIT: usize = 100 * 1024 * 1024;

pub(super) fn endpoint(raw: &str) -> Result<Url, String> {
    let url = Url::parse(raw).map_err(|e| e.to_string())?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if !url.username().is_empty()
        || url.password().is_some()
        || !(url.scheme() == "https" || local && url.scheme() == "http")
    {
        return Err("Use HTTPS for a remote provider or HTTP on localhost".into());
    }
    Ok(url)
}

#[derive(Debug)]
pub(super) struct Asset {
    pub kind: String,
    pub name: String,
    pub bytes: Vec<u8>,
}
#[derive(Debug)]
pub(super) struct Transfer {
    pub library: String,
    pub place: bool,
    pub assets: Vec<Asset>,
}

fn decode(input: &str, compression: &str, limit: usize) -> Result<Vec<u8>, String> {
    if input.is_empty() || input.len() > LIMIT * 2 {
        return Err("Invalid transfer size".into());
    }
    let buf = STANDARD.decode(input).map_err(|e| e.to_string())?;
    let bytes = match compression.to_ascii_uppercase().as_str() {
        "" | "NONE" => buf,
        "ZSTD" => {
            let mut data = Vec::new();
            let mut reader = ruzstd::decoding::StreamingDecoder::new(buf.as_slice())
                .map_err(|e| e.to_string())?;
            reader
                .by_ref()
                .take(limit as u64 + 1)
                .read_to_end(&mut data)
                .map_err(|e| e.to_string())?;
            if !reader.get_ref().is_empty() {
                return Err("Unexpected data after compressed frame".into());
            }
            data
        }
        _ => return Err("Unknown provider compression".into()),
    };
    if bytes.is_empty() || bytes.len() > limit {
        return Err("Asset exceeds the available download budget or is empty".into());
    }
    Ok(bytes)
}
fn field<'a>(obj: &'a Value, name: &str) -> &'a str {
    obj[name].as_str().unwrap_or("")
}

fn asset(kind: &str, name: &str, bytes: Vec<u8>) -> Result<Asset, String> {
    if !matches!(kind, "symbol" | "footprint" | "3dmodel" | "spice") {
        return Err(format!("Unknown component asset {kind}"));
    }
    if name.is_empty()
        || name.starts_with('.')
        || name.contains(['/', '\\', ':'])
        || name.chars().any(char::is_control)
    {
        return Err("Invalid remote part name".into());
    }
    Ok(Asset {
        kind: kind.into(),
        name: name.into(),
        bytes,
    })
}

fn transfer(cmd: &str, params: &Value, data: &str, limit: usize) -> Result<Transfer, String> {
    let mode = field(params, "mode").to_ascii_uppercase();
    if !matches!(mode.as_str(), "" | "SAVE" | "PLACE") {
        return Err("Unknown transfer mode".into());
    }
    let mut result = Transfer {
        library: field(params, "library").into(),
        place: cmd == "PLACE_COMPONENT" || mode == "PLACE",
        assets: Vec::new(),
    };
    let bytes = decode(data, field(params, "compression"), limit)?;
    if matches!(cmd, "DL_COMPONENT" | "PLACE_COMPONENT") {
        let rows: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        let rows = rows.as_array().ok_or("Expected component asset list")?;
        if rows.is_empty() || rows.len() > 512 {
            return Err("Invalid component asset count".into());
        }
        let mut remaining = limit;
        for row in rows {
            let bytes = decode(field(row, "content"), field(row, "compression"), remaining)?;
            remaining -= bytes.len();
            if !format!("{:x}", Sha256::digest(&bytes)).eq_ignore_ascii_case(field(row, "checksum"))
            {
                return Err(format!("Checksum mismatch for {}", field(row, "name")));
            }
            result
                .assets
                .push(asset(field(row, "type"), field(row, "name"), bytes)?);
        }
    } else {
        let (kind, expected) = match cmd {
            "DL_SYMBOL" => ("symbol", "KICAD_SYMBOL_V1"),
            "DL_FOOTPRINT" => ("footprint", "KICAD_FOOTPRINT_V1"),
            "DL_3DMODEL" => ("3dmodel", "KICAD_3D_MODEL_STEP"),
            "DL_SPICE" => ("spice", "KICAD_SPICE_MODEL_V1"),
            _ => return Err("Unknown provider command".into()),
        };
        if !field(params, "content_type").eq_ignore_ascii_case(expected) {
            return Err("Unexpected provider content type".into());
        }
        result
            .assets
            .push(asset(kind, field(params, "name"), bytes)?);
    }
    Ok(result)
}

pub(super) struct Session {
    id: String,
    next: u64,
    pub panel: Url,
    pub name: String,
    limit: usize,
}
impl Session {
    pub fn new(origin: &Url, meta: &Value) -> Result<Self, String> {
        let panel = endpoint(field(meta, "panel_url"))?;
        if panel.origin() != origin.origin() {
            return Err("The panel and its provider must share an origin".into());
        }
        let mut token = [0u8; 16];
        getrandom::fill(&mut token).map_err(|e| e.to_string())?;
        token[6] = (token[6] & 15) | 64;
        token[8] = (token[8] & 63) | 128;
        let hex = format!("{:032x}", u128::from_be_bytes(token));
        let id = format!(
            "{}-{}-{}-{}-{}",
            &hex[..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..]
        );
        let limit = meta["max_download_bytes"]
            .as_u64()
            .filter(|x| *x > 0)
            .unwrap_or(LIMIT as u64)
            .min(LIMIT as u64) as usize;
        Ok(Self {
            id,
            next: 1,
            panel,
            name: field(meta, "provider_name").into(),
            limit,
        })
    }
    pub fn hello(&self) -> Value {
        json!({"version":1,"session_id":self.id,"message_id":1,"command":"NEW_SESSION","status":"OK","parameters":{"client_name":"Backplane-eCAD","client_version":"10.99.0","supported_versions":[1]}})
    }
    pub fn receive(
        &mut self,
        msg: &Value,
        import: impl FnOnce(Transfer) -> Result<(), String>,
    ) -> Option<Value> {
        if msg.get("response_to").is_some() {
            return None;
        }
        let cmd = field(msg, "command");
        self.next += 1;
        let mut reply = json!({"version":1,"session_id":self.id,"message_id":self.next,"response_to":msg["message_id"],"command":cmd});
        let result = if msg["version"] != 1
            || field(msg, "session_id") != self.id
            || !msg["message_id"].is_u64()
        {
            Err("Invalid provider session or message".to_string())
        } else {
            match cmd {
                "NEW_SESSION" => Ok(self.hello()["parameters"].clone()),
                "GET_KICAD_VERSION" => Ok(json!({"kicad_version":"10.99.0"})),
                "LIST_SUPPORTED_VERSIONS" => Ok(json!({"supported_versions":[1]})),
                "GET_SOURCE_INFO" => Ok(
                    json!({"provider_name":self.name,"panel_url":self.panel.as_str(),"supports_inline_payloads":true}),
                ),
                "CAPABILITIES" => Ok(
                    json!({"commands":["NEW_SESSION","GET_KICAD_VERSION","LIST_SUPPORTED_VERSIONS","GET_SOURCE_INFO","CAPABILITIES","DL_SYMBOL","DL_FOOTPRINT","DL_COMPONENT","PLACE_COMPONENT","DL_3DMODEL","DL_SPICE"],"compression":["NONE","ZSTD"],"max_message_size":self.limit}),
                ),
                _ => transfer(cmd, &msg["parameters"], field(msg, "data"), self.limit)
                    .and_then(import)
                    .map(|_| json!({})),
            }
        };
        match result {
            Ok(params) => {
                reply["status"] = json!("OK");
                reply["parameters"] = params;
            }
            Err(e) => {
                reply["status"] = json!("ERROR");
                reply["error_code"] = json!("INVALID_PARAMETERS");
                reply["error_message"] = json!(e);
            }
        }
        Some(reply)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn provider_handshake_and_payload_limits() {
        let origin = endpoint("http://localhost:8090").unwrap();
        assert!(endpoint("http://example.com").is_err());
        let mut session = Session::new(
            &origin,
            &json!({"panel_url":origin.as_str(),"max_download_bytes":5}),
        )
        .unwrap();
        let mut msg = session.hello();
        msg["command"] = json!("DL_SYMBOL");
        msg["parameters"] = json!({"content_type":"KICAD_SYMBOL_V1","name":"R","mode":"PLACE"});
        msg["data"] = json!(STANDARD.encode(b"small"));
        let reply = session
            .receive(&msg, |transfer| {
                assert!(transfer.place);
                assert_eq!(transfer.assets[0].bytes, b"small");
                Ok(())
            })
            .unwrap();
        assert_eq!(reply["status"], "OK");
        msg["data"] = json!(STANDARD.encode(b"larger"));
        assert_eq!(
            session.receive(&msg, |_| panic!()).unwrap()["status"],
            "ERROR"
        );
        msg["session_id"] = json!("old");
        msg["data"] = json!(STANDARD.encode(b"small"));
        assert_eq!(
            session.receive(&msg, |_| panic!()).unwrap()["status"],
            "ERROR"
        );
    }
}

use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdout, Command, Stdio},
};

struct Browser {
    child: Child,
    output: BufReader<ChildStdout>,
    seq: u64,
    _dir: tempfile::TempDir,
}
impl Drop for Browser {
    fn drop(&mut self) {
        self.child.stdin.take();
        for _ in 0..20 {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn browser_path() -> Result<PathBuf, String> {
    let name = format!("backplane-browser{}", std::env::consts::EXE_SUFFIX);
    let mut paths: Vec<PathBuf> = std::env::var_os("BACKPLANE_BROWSER")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        paths.push(dir.join(&name));
        paths.push(dir.join("../Resources").join(&name));
    }
    if let Some(path) = std::env::var_os("PATH") {
        paths.extend(std::env::split_paths(&path).map(|p| p.join(&name)))
    }
    paths
        .into_iter()
        .find(|p| p.is_absolute() && p.is_file())
        .ok_or("Cannot find backplane-browser beside the editor or on PATH".into())
}
impl Browser {
    fn new(headed: bool) -> Result<Self, String> {
        let io = |e: std::io::Error| e.to_string();
        let dir = tempfile::tempdir().map_err(io)?;
        let mut cmd = Command::new(browser_path()?);
        if headed {
            cmd.arg("--headed");
        }
        let mut child = cmd
            .arg("--profile")
            .arg(dir.path().join("profile"))
            .arg("--frames")
            .arg(dir.path().join("panel.rgb"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(io)?;
        let output = BufReader::new(child.stdout.take().ok_or("Missing provider output")?);
        Ok(Self {
            child,
            output,
            seq: 0,
            _dir: dir,
        })
    }
    fn call(&mut self, mut req: Value) -> Result<Value, String> {
        self.seq += 1;
        req["id"] = json!(self.seq);
        writeln!(
            self.child.stdin.as_mut().ok_or("Closed provider panel")?,
            "{req}"
        )
        .map_err(|e| e.to_string())?;
        loop {
            let mut line = String::new();
            if self
                .output
                .read_line(&mut line)
                .map_err(|e| e.to_string())?
                == 0
            {
                return Err("Provider browser closed".into());
            }
            let mut resp: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
            if resp["id"] != self.seq {
                continue;
            }
            return if resp["ok"] == true {
                Ok(resp["result"].take())
            } else {
                Err(field(&resp, "error").into())
            };
        }
    }
    fn eval(&mut self, expr: &str) -> Result<Value, String> {
        self.call(json!({"op":"evaluate","expression":expr}))
    }
}

pub(super) struct Panel {
    browser: Browser,
    pub session: Session,
    pending: Option<Value>,
}
impl Panel {
    pub fn open(raw: &str, headed: bool) -> Result<Self, String> {
        let url = endpoint(raw)?;
        let metadata = if url.path() == "/" {
            url.join("/.well-known/kicad-remote-provider")
                .map_err(|e| e.to_string())?
        } else {
            url.clone()
        };
        let mut browser = Browser::new(headed)?;
        browser.call(json!({"op":"open","url":metadata.as_str(),"width":880,"height":820}))?;
        let meta = browser.eval("JSON.parse(document.body.innerText)")?;
        let session = Session::new(&url, &meta)?;
        browser.call(json!({"op":"navigate","url":session.panel.as_str()}))?;
        let mut panel = Self {
            browser,
            session,
            pending: None,
        };
        panel.install()?;
        Ok(panel)
    }
    fn eval(&mut self, expr: &str) -> Result<Value, String> {
        let origin = json!(self.session.panel.origin().ascii_serialization());
        self.browser.eval(&format!("(async()=>{{if(location.origin!=={origin})throw Error('Provider origin changed'); {expr} }})()"))
    }
    fn install(&mut self) -> Result<(), String> {
        self.eval(r#"
            const messages = [];
            const receive = data => {
                const text = typeof data === 'string' ? data : JSON.stringify(data);
                if (messages.length >= 32 || text.length > 209715200) throw Error('Provider backlog too large');
                messages.push(text);
            };
            window.webkit ??= {};
            window.webkit.messageHandlers ??= {};
            window.webkit.messageHandlers.kicad = {postMessage:receive};
            window.ecadRead = () => {
                if(!messages.length) return null;
                const chunk=messages[0].slice(0,16000);
                messages[0]=messages[0].slice(chunk.length);
                const more=messages[0].length!==0;
                if(!more) messages.shift();
                return [chunk,more];
            };
        "#)?;
        self.send(&self.session.hello())
    }
    fn send(&mut self, value: &Value) -> Result<(), String> {
        let encoded = json!(value.to_string());
        self.eval(&format!("window.kiclient.postMessage({encoded});"))?;
        Ok(())
    }
    pub fn complete(&mut self, result: Result<(), String>) -> Result<(), String> {
        let mut reply = self.pending.take().ok_or("No pending transfer")?;
        if let Err(e) = result {
            reply["status"] = json!("ERROR");
            reply["error_code"] = json!("IMPORT_FAILED");
            reply["error_message"] = json!(e);
        }
        self.send(&reply)
    }
    pub fn next(&mut self) -> Result<Option<Transfer>, String> {
        let mut text = String::new();
        loop {
            let chunk = self.eval("return window.ecadRead();")?;
            if chunk.is_null() {
                return Ok(None);
            }
            text.push_str(chunk[0].as_str().ok_or("Invalid provider message")?);
            if text.len() > 2 * LIMIT {
                return Err("Provider message too large".into());
            }
            if chunk[1] != true {
                break;
            }
        }
        let msg = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        let mut asset = None;
        if let Some(reply) = self.session.receive(&msg, |t| {
            asset = Some(t);
            Ok(())
        }) {
            if asset.is_some() {
                self.pending = Some(reply)
            } else {
                self.send(&reply)?
            }
        }
        Ok(asset)
    }
}

#[cfg(test)]
#[test]
#[ignore = "requires the KiCad WebView sample provider and backplane-browser"]
fn remote_provider_live() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(sample_import(dir.path()), "remote_Passives:R");
}

#[cfg(test)]
pub(super) fn sample_import(dir: &std::path::Path) -> String {
    let mut panel = Panel::open(&std::env::var("KICAD_PROVIDER_TEST_URL").unwrap(), false).unwrap();
    panel
        .eval("document.querySelector('#parts-root button').click();")
        .unwrap();
    let mut placed = None;
    let mut saved = super::Saved::new();
    let mut kinds = std::collections::BTreeSet::new();
    for _ in 0..60 {
        if let Some(t) = panel.next().unwrap() {
            let id = super::save(dir, &t, &mut saved).unwrap();
            if t.place {
                placed = id;
            }
            for asset in t.assets {
                assert!(!asset.bytes.is_empty());
                kinds.insert(asset.kind);
            }
            panel.complete(Ok(())).unwrap();
            if t.place {
                break;
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for kind in ["symbol", "footprint", "spice", "3dmodel"] {
        assert!(kinds.contains(kind), "{kinds:?}")
    }
    placed.expect("provider did not send PLACE")
}
