//! KiCad MDW v1. A private backend process per workspace session, with
//! request IDs checked both in the NNG frame and in the Protobuf envelope.
use std::{
    io::{Read, Write},
    path::Path,
    process::{Child, Command},
    time::{Duration, Instant},
};

#[cfg(unix)]
type Stream = std::os::unix::net::UnixStream;
#[cfg(windows)]
type Stream = std::fs::File;

fn var(mut v: u64, out: &mut Vec<u8>) {
    while v >= 128 {
        out.push((v as u8) | 128);
        v >>= 7;
    }
    out.push(v as u8)
}
fn take(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0;
    for shift in (0..64).step_by(7) {
        let (&a, rest) = b.split_first()?;
        *b = rest;
        if shift == 63 && a > 1 {
            return None;
        }
        v |= ((a & 127) as u64) << shift;
        if a < 128 {
            return Some(v);
        }
    }
    None
}
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Msg(Vec<u8>);
impl Msg {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn bytes(mut self, k: u64, v: impl AsRef<[u8]>) -> Self {
        let b = v.as_ref();
        var(k * 8 + 2, &mut self.0);
        var(b.len() as u64, &mut self.0);
        self.0.extend(b);
        self
    }
    pub fn nested(self, k: u64, v: Self) -> Self {
        self.bytes(k, v.0)
    }
    pub fn number(mut self, k: u64, v: u64) -> Self {
        var(k * 8, &mut self.0);
        var(v, &mut self.0);
        self
    }
    fn fields(&self, key: u64) -> Option<Vec<(u64, &[u8])>> {
        let mut out = vec![];
        let mut b = &self.0[..];
        while !b.is_empty() {
            let tag = take(&mut b)?;
            let pair = match tag & 7 {
                0 => (take(&mut b)?, &[][..]),
                t @ (1 | 2 | 5) => {
                    let size = match t {
                        1 => 8,
                        5 => 4,
                        _ => usize::try_from(take(&mut b)?).ok()?,
                    };
                    let (data, rest) = b.split_at_checked(size)?;
                    b = rest;
                    (0, data)
                }
                _ => return None,
            };
            if tag >> 3 == key {
                out.push(pair);
            }
        }
        Some(out)
    }
    pub fn all(&self, k: u64) -> Vec<Self> {
        self.fields(k)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, b)| Self(b.to_vec()))
            .collect()
    }
    pub fn sub(&self, k: u64) -> Self {
        self.all(k).into_iter().next().unwrap_or_default()
    }
    pub fn text(&self, k: u64) -> String {
        String::from_utf8_lossy(&self.sub(k).0).into_owned()
    }
    pub fn num(&self, k: u64) -> u64 {
        self.fields(k)
            .and_then(|v| v.first().map(|p| p.0))
            .unwrap_or(0)
    }
}
pub fn unique() -> String {
    let mut raw = [0u8; 32];
    getrandom::fill(&mut raw).expect("OS random source");
    raw.iter().map(|b| format!("{b:02x}")).collect()
}
struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
pub struct Backend {
    stream: Stream,
    _child: Process,
    _folder: tempfile::TempDir,
    channel: String,
    seq: u32,
}
fn io(e: std::io::Error) -> String {
    e.to_string()
}
impl Backend {
    pub fn open(executable: &Path, root: &Path, locator: &str) -> Result<Self, String> {
        let folder = tempfile::Builder::new()
            .prefix("mdw-")
            .tempdir()
            .map_err(io)?;
        #[cfg(unix)]
        let addr = folder.path().join("control").to_string_lossy().into_owned();
        #[cfg(windows)]
        let addr = format!("ecad-mdw-{}", unique());
        let channel = unique();
        let mut cmd = Command::new(executable);
        cmd.arg("--kicad-mdw")
            .arg("--control")
            .arg(format!("ipc://{addr}"))
            .arg("--events")
            .arg(format!("ipc://{addr}-events"))
            .arg("--parent-pid")
            .arg(std::process::id().to_string())
            .env("KICAD_MDW_TOKEN", &channel);
        let mut child = Process(cmd.spawn().map_err(io)?);
        let start = Instant::now();
        let mut stream = loop {
            #[cfg(unix)]
            let opened = Stream::connect(&addr);
            #[cfg(windows)]
            let opened = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(format!(r"\\.\pipe\{addr}"));
            match opened {
                Ok(s) => break s,
                Err(e) if start.elapsed() > Duration::from_secs(8) => return Err(io(e)),
                _ => {}
            }
            if let Some(exit) = child.0.try_wait().map_err(io)? {
                return Err(format!("Team library backend exited with {exit}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        #[cfg(unix)]
        {
            stream
                .set_read_timeout(Some(Duration::from_secs(60)))
                .map_err(io)?;
            stream
                .set_write_timeout(Some(Duration::from_secs(15)))
                .map_err(io)?;
        }
        stream.write_all(b"\0SP\0\0\x30\0\0").map_err(io)?;
        let mut reply = [0; 8];
        stream.read_exact(&mut reply).map_err(io)?;
        if reply != *b"\0SP\0\0\x31\0\0" {
            return Err("Invalid workspace transport greeting".into());
        }
        let mut this = Self {
            stream,
            _child: child,
            _folder: folder,
            channel,
            seq: 0,
        };
        let binding = Msg::new()
            .bytes(1, locator)
            .bytes(2, locator)
            .bytes(3, root.to_string_lossy().as_bytes());
        let hello = this.call(
            "Hello",
            Msg::new()
                .nested(1, Msg::new().number(1, 1))
                .nested(2, binding),
        )?;
        if hello.sub(1).num(1) != 1 {
            return Err("Unknown team library protocol version".into());
        }
        Ok(this)
    }
    // Each page belongs to the same backend session and snapshot.
    pub fn pages(&mut self, method: &str, key: &str) -> Result<Vec<Msg>, String> {
        let mut token = String::new();
        let mut seen = std::collections::BTreeSet::new();
        let mut rows = vec![];
        loop {
            if !seen.insert(token.clone()) || seen.len() > 4096 {
                return Err("Invalid workspace pagination".into());
            }
            let page = Msg::new().number(1, 256).bytes(2, token);
            let reply = self.call(method, Msg::new().bytes(1, key).nested(2, page))?;
            rows.extend(reply.all(1));
            token = reply.text(2);
            if token.is_empty() {
                return Ok(rows);
            }
        }
    }
    pub fn call(&mut self, method: &str, payload: Msg) -> Result<Msg, String> {
        self.seq += 1;
        let id = self.seq.to_string();
        let any = Msg::new()
            .bytes(1, format!("type.googleapis.com/kiapi.mdw.{method}"))
            .nested(2, payload);
        let req = Msg::new()
            .bytes(1, &self.channel)
            .bytes(2, &id)
            .nested(3, any);
        let mut head = [1u8; 13];
        head[1..9].copy_from_slice(&(req.0.len() as u64 + 4).to_be_bytes());
        head[9..].copy_from_slice(&(self.seq | 0x80000000).to_be_bytes());
        self.stream.write_all(&head).map_err(io)?;
        self.stream.write_all(&req.0).map_err(io)?;
        let mut echoed = [0u8; 13];
        self.stream.read_exact(&mut echoed).map_err(io)?;
        let size = u64::from_be_bytes(echoed[1..9].try_into().unwrap());
        if echoed[0] != 1 || echoed[9..] != head[9..] || !(4..=67108864).contains(&size) {
            return Err("Invalid workspace reply frame".into());
        }
        let mut reply = Msg(vec![0; size as usize - 4]);
        self.stream.read_exact(&mut reply.0).map_err(io)?;
        if reply.text(1) != self.channel || reply.text(2) != id {
            return Err("Unexpected workspace reply".into());
        }
        let err = reply.sub(3);
        if err.num(1) != 1 {
            return Err(format!("Workspace error {} — {}", err.num(1), err.text(2)));
        }
        let answer = reply.sub(4);
        if !answer.text(1).ends_with(&format!(
            "/kiapi.mdw.{}Reply",
            method.trim_end_matches("Request")
        )) {
            return Err(format!("Unexpected reply to {method}"));
        }
        Ok(answer.sub(2))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_multibyte_and_truncated_fields() {
        let msg = Msg::new().number(1, 16384).bytes(2, "abc").bytes(2, "def");
        assert_eq!(msg.num(1), 16384);
        assert_eq!(msg.all(2).len(), 2);
        assert!(Msg(vec![10, 128]).fields(1).is_none());
    }
    #[test]
    #[ignore = "requires KICAD_MDW_GIT and a disposable KICAD_MDW_FIXTURE"]
    fn workspace_git_backend() {
        let exe = std::env::var("KICAD_MDW_GIT").unwrap();
        let fixture = std::env::var("KICAD_MDW_FIXTURE").unwrap();
        let folder = tempfile::tempdir().unwrap();
        let root = folder
            .path()
            .join("Team copy")
            .to_string_lossy()
            .into_owned();
        let mut backend = Backend::open(
            Path::new(&exe),
            Path::new(&root),
            &format!("{fixture}/../remote.git"),
        )
        .unwrap();
        backend
            .call(
                "MaterializeSharedLibrariesRequest",
                Msg::new().bytes(1, &root).bytes(3, unique()),
            )
            .unwrap();
        let libs = backend
            .call("ListSharedLibrariesRequest", Msg::new())
            .unwrap();
        let lib = libs
            .all(1)
            .into_iter()
            .find(|l| l.text(4).contains("Fixture"))
            .unwrap();
        let members = backend.pages("ListMembersRequest", &lib.text(1)).unwrap();
        assert!(!members.is_empty());
        let member = &members[0];
        assert!(!member.text(1).is_empty());
        assert_eq!(member.text(5), "Fixture.kicad_sym");
        let revisions = backend
            .pages("GetRevisionHistoryRequest", &member.text(1))
            .unwrap();
        assert!(revisions.is_empty(), "Fixture has no published releases");
        assert!(
            backend
                .pages("ListLocalChangesRequest", &root)
                .unwrap()
                .is_empty()
        );
        let updated = backend
            .call(
                "UpdateSharedLibrariesRequest",
                Msg::new().bytes(1, &root).bytes(3, unique()),
            )
            .unwrap();
        assert!(updated.all(3).is_empty());
        assert_eq!(updated.all(5).len(), members.len());
    }
}
