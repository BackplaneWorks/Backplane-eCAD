//! KiCad's `ReloadDocument` and `ResolveConflict`: the bytes. What they do is `editors::pane::watch`.
use super::*;
use std::time::Duration;

pub(super) const RELOAD: &str = "kiapi.backplane.embed.ReloadDocument";
pub(super) const RESOLVE: &str = "kiapi.backplane.embed.ResolveConflict";

/// The frame kind, the file, and KiCad's `ReloadMode` or `ConflictChoice`.
fn parse(request: &[u8]) -> Option<(u64, String, u64)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let (mut kind, mut path, mut how) = (0, Some(String::new()), 0);
    plan::fields(raw, |key, value, data| match key {
        8 => kind = value,
        18 => path = String::from_utf8(data.to_vec()).ok(),
        24 => how = value,
        _ => {}
    })?;
    Some((kind, path?, how))
}

/// `probe` is the engine's answer to a harmless question by the same client: its refusal stands.
pub(super) fn reload(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let resolve = kind(request) == Some(RESOLVE);
    let Some((kind, path, how)) = parse(request) else {
        return action::refusal(&probe, 3, if resolve { "Malformed ResolveConflict" } else { "Malformed ReloadDocument" });
    };
    let how = match (resolve, how) {
        (true, 1) => "keep",
        (true, 2) | (false, 1) => "discard",
        (true, _) => return action::refusal(&probe, 3, "choice must be CC_KEEP or CC_RELOAD"),
        (false, _) => "clean",
    };
    let raw = IpcCommand::Raw { cmd: "document.reload".into(), params: json!({"kind": kind, "path": path, "how": how}) };
    // A large board takes seconds to read.
    match client.call_with(raw, IpcContext::default(), Duration::from_secs(60)) {
        Ok(answer) => match answer["status"].as_u64() {
            Some(0) => {
                let result = answer["result"].as_u64().unwrap_or(0) as u8;
                let frame = serde_json::from_value::<events::Frame>(answer["frame"].clone()).map(|f| field(2, &f.encode()));
                let name = if resolve { "kiapi.backplane.embed.ResolveConflictResponse" } else { "kiapi.backplane.embed.ReloadDocumentResponse" };
                plan::response(&probe, name, &[vec![8, result], frame.unwrap_or_default()].concat())
            }
            Some(status) => action::refusal(&probe, status as u8, answer["error"].as_str().unwrap_or_default()),
            None => action::refusal(&probe, 9, "No answer from the editor"),
        },
        Err(why) => action::refusal(&probe, 9, &why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reload_goes_to_the_editor_and_its_result_comes_back() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let probe = plan::response(&field(2, &[8, 1]), "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |name: &str, data: &[u8]| field(2, &[field(1, name.as_bytes()), field(2, data)].concat());
        let status = |reply: &[u8]| part(reply, 2).unwrap()[1];
        let denied = field(2, &[8, 6]);
        assert_eq!(reload(&ask(RELOAD, &[8, 1]), denied.clone(), &client), denied);
        assert_eq!(status(&reload(&ask(RELOAD, &[8]), probe.clone(), &client)), 3);
        // No choice.
        assert_eq!(status(&reload(&ask(RESOLVE, &[8, 1]), probe.clone(), &client)), 3);
        let job = std::thread::spawn(move || {
            let body = |reply: &[u8], name: &str| {
                let any = part(reply, 3).unwrap();
                assert!(part(any, 1).unwrap().ends_with(name.as_bytes()));
                part(any, 2).unwrap().to_vec()
            };
            let done = body(&reload(&ask(RELOAD, &[8, 1]), probe.clone(), &client), "embed.ReloadDocumentResponse");
            assert_eq!(done[..2], [8, 1]);
            assert_eq!(part(part(&done, 2).unwrap(), 3).unwrap(), b"b");
            assert_eq!(status(&reload(&ask(RELOAD, &[&field(2, b"/x/b.kicad_pcb")[..], &[24, 1]].concat()), probe.clone(), &client)), 7);
            let kept = body(&reload(&ask(RESOLVE, &[8, 2, 24, 1]), probe.clone(), &client), "embed.ResolveConflictResponse");
            assert_eq!(kept, [8, 2]);
            reload(&ask(RESOLVE, &[8, 2, 24, 2]), probe.clone(), &client);
        });
        for (asked, reply) in [
            (json!({"kind": 1, "path": "", "how": "clean"}), json!({"status": 0, "result": 1, "frame": {"kind": 1, "document": "/x/b.kicad_pcb", "title": "b", "modified": false, "shown": true}})),
            (json!({"kind": 0, "path": "/x/b.kicad_pcb", "how": "discard"}), json!({"status": 7, "error": "busy"})),
            (json!({"kind": 2, "path": "", "how": "keep"}), json!({"status": 0, "result": 2, "frame": null})),
            (json!({"kind": 2, "path": "", "how": "discard"}), json!({"status": 0, "result": 1})),
        ] {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let env = bridge.drain_requests().pop().unwrap();
            let IpcCommand::Raw { cmd, params } = &env.command else { panic!() };
            assert_eq!((cmd.as_str(), params), ("document.reload", &asked));
            env.reply_ok(reply);
        }
        job.join().unwrap();
    }
}
