//! The field simulator's window over the socket: `OpenOpenEmsFrame` and `ShowFrame` open it, and
//! `SetOpenEmsSettings` waits for no run in it and is taken over by it. The engine does the rest.
use super::*;
use std::time::Duration;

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
/// The board a request names: its path when the folder is told too, else its name, or nothing.
fn board(request: &[u8]) -> String {
    let spec = part(request, 2).and_then(|any| part(any, 2)).and_then(|body| part(body, 1)).unwrap_or_default();
    let text = |from: &[u8], n| part(from, n).map(|t| String::from_utf8_lossy(t).into_owned()).unwrap_or_default();
    let (name, dir) = (text(spec, 4), part(spec, 5).map(|p| text(p, 2)).unwrap_or_default());
    if name.is_empty() || dir.is_empty() { name } else { std::path::Path::new(&dir).join(name).display().to_string() }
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
    if plan::documents(&probe).is_none() {
        return Ok(Some(probe));
    }
    let ask = |cmd: &str| client.call_with(IpcCommand::Raw { cmd: cmd.into(), params: json!({"board": board(request)}) }, IpcContext::default(), Duration::from_secs(10));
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
    fn a_request_names_its_board() {
        let spec = [field(4, b"a.kicad_pcb"), field(5, &[field(1, b"a"), field(2, b"/x")].concat())].concat();
        assert_eq!(board(&request(SET, &field(1, &spec))), std::path::Path::new("/x").join("a.kicad_pcb").display().to_string());
        assert_eq!(board(&request(SET, &field(1, &field(4, b"a.kicad_pcb")))), "a.kicad_pcb");
        assert_eq!(board(&request(SET, b"")), "");
    }

    #[test]
    fn the_window_opens_and_takes_new_settings_when_idle() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let ok = [field(1, b"token"), field(2, &[8, 1])].concat();
        let probe = plan::response(&ok, "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{\"documents\":[]}"));
        let bad = action::refusal(&probe, 3, "no such board");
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
            let (reply, asked) = run(request(OPEN, b"\x0a\x02hi"), &[("em.show", Ok(frame.clone()))], ok.clone());
            assert_eq!((reply, asked), (ok.clone(), vec![(GET.to_owned(), true)]));
            // Another board opens nothing.
            assert_eq!(run(request(OPEN, b""), &[], bad.clone()).0, bad);
            let (reply, asked) = run(request(SET, b""), &[("em.idle", Err("busy"))], ok.clone());
            assert_eq!((reply, asked), (action::refusal(&probe, 3, "busy"), vec![]));
            assert_eq!(run(request(SET, b""), &[("em.idle", Ok(json!({}))), ("em.changed", Ok(json!({})))], ok.clone()).0, ok);
            assert_eq!(run(request(SET, b""), &[("em.idle", Ok(json!({})))], bad.clone()).0, bad);
            let (reply, asked) = run(request(SHOW, &[8, 9]), &[("em.show", Ok(frame))], ok.clone());
            let frame = events::Frame { kind: 9, title: "EM".into(), shown: true, ..Default::default() };
            assert_eq!((plan::payload(&reply, "kiapi.backplane.embed.ShowFrameResponse").unwrap(), asked.len()), (&field(1, &frame.encode())[..], 0));
        });
        assert!(ours(&request(SHOW, &[8, 9])) && !ours(&request(SHOW, &[8, 1])) && !ours(&request(GET, b"")));
        // A client that the engine does not know is refused by it.
        assert_eq!(serve(&request(OPEN, b""), bad.clone(), &client, |_| unreachable!()).unwrap().unwrap(), bad);
    }
}
