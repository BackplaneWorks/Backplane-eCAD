//! The field simulator's window over the socket: `OpenOpenEmsFrame` and `ShowFrame` open it, and
//! `SetOpenEmsSettings` waits for no run in it and is taken over by it. The engine does the rest.
use super::*;
use std::{path::Path, time::Duration};

const OPEN: &str = "kiapi.backplane.openems.OpenOpenEmsFrame";
const SET: &str = "kiapi.backplane.openems.SetOpenEmsSettings";
const GET: &str = "kiapi.backplane.openems.GetOpenEmsSettings";
const SHOW: &str = "kiapi.backplane.embed.ShowFrame";
/// `FK_EM_SIMULATOR`
const FRAME: u64 = 9;

/// The frame kind of a `ShowFrame`, and whether it is only to be made ready.
fn shown(request: &[u8]) -> Option<(u64, bool)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let (mut kind, mut early) = (0, false);
    plan::fields(raw, |key, value, _| match key {
        8 => kind = value,
        72 => early = value != 0,
        _ => {}
    })?;
    Some((kind, early))
}
/// Whether the request is one for this window.
pub(super) fn ours(request: &[u8]) -> bool {
    match kind(request) {
        Some(OPEN | SET) => true,
        Some(SHOW) => shown(request).is_some_and(|s| s.0 == FRAME),
        _ => false,
    }
}
/// The same request under another name.
fn renamed(request: &[u8], name: &str) -> Vec<u8> {
    let body = part(request, 2).and_then(|any| part(any, 2)).unwrap_or_default();
    let any = [field(1, format!("type.googleapis.com/{name}").as_bytes()), field(2, body)].concat();
    [field(1, part(request, 1).unwrap_or_default()), field(2, &any)].concat()
}
/// The request with the full path of the board it names, and that path. As in the engine a name alone means the
/// first board of `list`, its open documents, so that the window and the engine never take different ones.
fn settled(request: &[u8], list: &[u8]) -> Option<(Vec<u8>, String)> {
    let (name, body) = (kind(request)?, part(part(request, 2)?, 2)?);
    let spec = part(body, 1)?;
    let text = |from, n| part(from, n).map_or(Some(""), |t| std::str::from_utf8(t).ok());
    let project = part(spec, 5).unwrap_or_default();
    let (file, stem, dir) = (text(spec, 4)?, text(project, 1)?, text(project, 2)?);
    if file.is_empty() { return None }
    let open: Value = serde_json::from_slice(list).ok()?;
    let board = open["documents"].as_array()?.iter().filter(|d| d["kind"] == "pcb").filter_map(|d| d["doc_id"].as_str()).find(|&d| {
        let path = Path::new(d);
        (d == file || path.file_name().is_some_and(|f| f == file))
            && (stem.is_empty() || path.file_stem().is_some_and(|f| f == stem))
            && (dir.is_empty() || path.parent() == Some(Path::new(dir)))
    })?;
    let (old, mut kind) = (spec, 0);
    plan::fields(old, |key, value, _| if key == 8 { kind = value })?;
    let mut spec = if kind == 0 { vec![] } else { vec![8, u8::try_from(kind).ok().filter(|k| *k < 128)?] };
    spec.extend(field(4, board.as_bytes()));
    if part(old, 5).is_some() { spec.extend(field(5, project)) }
    let mut whole = field(1, &spec);
    plan::fields(body, |key, _, data| if key & 7 == 2 && key != 10 { whole.extend(field(key >> 3, data)) })?;
    let any = [field(1, format!("type.googleapis.com/{name}").as_bytes()), field(2, &whole)].concat();
    Some(([field(1, part(request, 1).unwrap_or_default()), field(2, &any)].concat(), board.to_owned()))
}
/// `OK` of a reply's status.
fn good(reply: &[u8]) -> bool {
    let mut status = 0;
    let read = plan::fields(part(reply, 2).unwrap_or_default(), |key, value, _| if key == 8 { status = value });
    read.is_some() && status == 1
}

/// `probe` is the engine's answer to a harmless question by the same client: its refusal stands.
/// `engine` answers a request, or nothing when the program ends.
pub(super) fn serve(request: &[u8], probe: Vec<u8>, client: &IpcClient, engine: impl Fn(&[u8]) -> io::Result<Option<Vec<u8>>>) -> io::Result<Option<Vec<u8>>> {
    let Some(list) = plan::documents(&probe) else { return Ok(Some(probe)) };
    let (request, board) = match settled(request, list) {
        Some(found) => found,
        None if kind(request) == Some(SHOW) => (request.to_vec(), String::new()),
        // The engine says what is wrong with it, and no window is asked.
        None => {
            let reply = engine(&renamed(request, GET))?;
            return Ok(reply.map(|r| if good(&r) { action::refusal(&probe, 3, "The board is not open") } else { r }));
        }
    };
    let request = request.as_slice();
    let ask = |cmd: &str| client.call_with(IpcCommand::Raw { cmd: cmd.into(), params: json!({"board": board}) }, IpcContext::default(), Duration::from_secs(10));
    let refused = |why: String| Ok(Some(action::refusal(&probe, if why.starts_with("KiCad is busy") { 7 } else { 3 }, &why)));
    match kind(request) {
        Some(SET) => {
            if let Err(why) = ask("em.idle") { return refused(why) }
            let reply = engine(request)?;
            if reply.as_deref().is_some_and(good) && let Err(why) = ask("em.changed") { return refused(why) }
            Ok(reply)
        }
        Some(SHOW) => {
            let early = shown(request).is_some_and(|s| s.1);
            // Nothing takes long here, so there is nothing to make ready.
            let frame = if early { events::Frame { kind: FRAME as u8, ..Default::default() } } else {
                match ask("em.show").and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string())) {
                    Ok(frame) => frame,
                    Err(why) => return refused(why),
                }
            };
            Ok(Some(plan::response(&probe, "kiapi.backplane.embed.ShowFrameResponse", &field(1, &frame.encode()))))
        }
        _ => {
            // The board it names is checked before anything opens. The answer is that of the settings.
            let reply = engine(&renamed(request, GET))?;
            if reply.as_deref().is_some_and(good) && let Err(why) = ask("em.show") { return refused(why) }
            Ok(reply)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn request(name: &str, body: &[u8]) -> Vec<u8> {
        renamed(&[field(1, b"token"), field(2, &field(2, body))].concat(), name)
    }

    #[test]
    fn a_request_names_one_board() {
        let list = json!({"documents": [{"kind": "sch", "doc_id": "/a/main.kicad_pcb"}, {"kind": "pcb", "doc_id": "/a/main.kicad_pcb"}, {"kind": "pcb", "doc_id": "/b/main.kicad_pcb"}]}).to_string();
        let ask = |file: &str, stem: &str, dir: &str| {
            let project = [field(1, stem.as_bytes()), field(2, dir.as_bytes())].concat();
            let spec = [vec![8, 3], field(4, file.as_bytes()), field(5, &project)].concat();
            let request = request(SET, &[field(1, &spec), field(2, b"\x08\x01")].concat());
            let (sent, board) = settled(&request, list.as_bytes())?;
            // The rest is as it was.
            let body = part(part(&sent, 2).unwrap(), 2).unwrap();
            let now = part(body, 1).unwrap();
            assert_eq!((kind(&sent), part(&sent, 1), part(body, 2)), (Some(SET), part(&request, 1), Some(&b"\x08\x01"[..])));
            assert_eq!((&now[..2], part(now, 4), part(now, 5)), (&[8, 3][..], Some(board.as_bytes()), Some(&project[..])));
            Some(board)
        };
        let [a, b] = ["/a/main.kicad_pcb", "/b/main.kicad_pcb"].map(|p| Some(p.to_owned()));
        assert_eq!(ask("main.kicad_pcb", "", ""), a);
        assert_eq!(ask("main.kicad_pcb", "main", "/b/"), b);
        assert_eq!(ask("/b/main.kicad_pcb", "", ""), b);
        for (file, stem, dir) in [("main.kicad_pcb", "", "/c"), ("main.kicad_pcb", "other", ""), ("other.kicad_pcb", "", ""), ("", "", "")] {
            assert_eq!(ask(file, stem, dir), None);
        }
    }

    #[test]
    fn the_window_opens_and_takes_new_settings_when_idle() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let ok = [field(1, b"token"), field(2, &[8, 1])].concat();
        let probe = plan::response(&ok, "kiapi.backplane.v2.ListDocumentsResponse", &field(1, br#"{"documents":[{"kind":"pcb","doc_id":"/a/main.kicad_pcb"}]}"#));
        let bad = action::refusal(&probe, 3, "no such board");
        let named = |name: &str, file: &str| request(name, &field(1, &[&[8, 3][..], &field(4, file.as_bytes())].concat()));
        let (open, set) = (named(OPEN, "/a/main.kicad_pcb"), named(SET, "/a/main.kicad_pcb"));
        std::thread::scope(|scope| {
            // What the window is asked, what it says, what the engine says, and what comes back.
            let run = |request: Vec<u8>, window: &[(&str, Result<Value, &str>)], engine: Vec<u8>| {
                let asked = RefCell::new(vec![]);
                let (probe, client, sent) = (probe.clone(), client.clone(), request.clone());
                let (up, down) = std::sync::mpsc::channel();
                let work = scope.spawn(move || {
                    serve(&request, probe, &client, |r| { up.send(r.to_vec()).unwrap(); Ok(Some(engine.clone())) }).unwrap().unwrap()
                });
                for (cmd, says) in window {
                    rx.recv().unwrap();
                    for r in bridge.drain_requests() {
                        assert!(matches!(&r.command, IpcCommand::Raw { cmd: c, .. } if c == cmd));
                        match says { Ok(v) => r.reply_ok(v.clone()), Err(e) => r.reply_err(*e) }
                    }
                }
                let reply = work.join().unwrap();
                asked.borrow_mut().extend(down.iter().map(|r: Vec<u8>| (kind(&r).unwrap().to_owned(), part(part(&r, 2).unwrap(), 2) == part(part(&sent, 2).unwrap(), 2))));
                (reply, asked.into_inner())
            };
            let frame = json!({"kind": 9, "document": "", "title": "EM", "modified": false, "shown": true});
            let (reply, asked) = run(open, &[("em.show", Ok(frame.clone()))], ok.clone());
            assert_eq!((reply, asked), (ok.clone(), vec![(GET.to_owned(), true)]));
            // Another board opens nothing.
            for name in [OPEN, SET] {
                let (reply, asked) = run(named(name, "other.kicad_pcb"), &[], bad.clone());
                assert_eq!((reply, asked), (bad.clone(), vec![(GET.to_owned(), true)]));
            }
            let (reply, asked) = run(set.clone(), &[("em.idle", Err("busy"))], ok.clone());
            assert_eq!((reply, asked), (action::refusal(&probe, 3, "busy"), vec![]));
            assert_eq!(run(set.clone(), &[("em.idle", Ok(json!({}))), ("em.changed", Ok(json!({})))], ok.clone()).0, ok);
            assert_eq!(run(set.clone(), &[("em.idle", Ok(json!({})))], bad.clone()).0, bad);
            let (reply, asked) = run(request(SHOW, &[8, 9]), &[("em.show", Ok(frame))], ok.clone());
            let frame = events::Frame { kind: 9, title: "EM".into(), shown: true, ..Default::default() };
            assert_eq!((plan::payload(&reply, "kiapi.backplane.embed.ShowFrameResponse").unwrap(), asked.len()), (&field(1, &frame.encode())[..], 0));
        });
        assert!(ours(&request(SHOW, &[8, 9])) && !ours(&request(SHOW, &[8, 1])) && !ours(&request(GET, b"")));
        // A client that the engine does not know is refused by it.
        assert_eq!(serve(&request(OPEN, b""), bad.clone(), &client, |_| unreachable!()).unwrap().unwrap(), bad);
    }
}
