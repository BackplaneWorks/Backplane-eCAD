//! KiCad's `OpenGerbers`: open or replace the files shown in GerbView (`FK_GERBVIEW`).
use super::*;
use std::time::Duration;

pub(super) const OPEN: &str = "kiapi.backplane.embed.OpenGerbers";

fn words(data: &[u8]) -> Option<String> {
    String::from_utf8(data.to_vec()).ok()
}

/// Decodes `kiapi.backplane.embed.OpenGerbers`.
/// Geometry fields (3..=6) are accepted and ignored because GPUI manages pane layout.
fn decode(raw: &[u8]) -> Option<Value> {
    let mut files = Vec::new();
    let mut show = false;
    let mut good = true;
    plan::fields(raw, |key, value, data| match key {
        10 => match words(data) {
            Some(path) => files.push(path),
            None => good = false,
        },
        16 => show = value != 0,
        _ => {}
    })?;
    good.then(|| json!({"files": files, "show": show}))
}

fn str_list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    value[key].as_array().into_iter().flatten().filter_map(Value::as_str)
}

fn encode_response(reply: &Value) -> Vec<u8> {
    let frame: events::Frame = serde_json::from_value(reply["frame"].clone()).unwrap_or_default();
    let mut out = field(1, &frame.encode());
    for f in str_list(reply, "loaded") {
        out.extend(field(2, f.as_bytes()));
    }
    for f in str_list(reply, "failed") {
        out.extend(field(3, f.as_bytes()));
    }
    for e in str_list(reply, "errors") {
        out.extend(field(4, e.as_bytes()));
    }
    out
}

/// `probe` is the engine's answer to a harmless question by the same client: its refusal stands.
pub(super) fn open(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let raw = part(request, 2).and_then(|any| part(any, 2)).unwrap_or_default();
    let Some(params) = decode(raw) else {
        return action::refusal(&probe, 3, "Malformed OpenGerbers");
    };
    let reply = match client.call_with(
        IpcCommand::Raw { cmd: "embed.open_gerbers".into(), params },
        IpcContext::default(),
        Duration::from_secs(60),
    ) {
        Ok(reply) => reply,
        Err(why) => return action::refusal(&probe, 9, &why),
    };
    let status = reply["status"].as_u64().unwrap_or(0) as u8;
    if status != 0 {
        return action::refusal(&probe, status, reply["error"].as_str().unwrap_or("Failed"));
    }
    plan::response(&probe, "kiapi.backplane.embed.OpenGerbersResponse", &encode_response(&reply))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn open_gerbers_codec_and_refusals() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let probe = plan::response(&field(2, &[8, 1]), "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |data: &[u8]| field(2, &[field(1, OPEN.as_bytes()), field(2, data)].concat());
        let status = |reply: &[u8]| part(reply, 2).unwrap()[1];

        let denied = field(2, &[8, 6]);
        assert_eq!(open(&ask(&[]), denied.clone(), &client), denied);
        // Malformed varint / invalid UTF-8 in files -> AS_BAD_REQUEST (3)
        assert_eq!(status(&open(&ask(&[16]), probe.clone(), &client)), 3);
        assert_eq!(status(&open(&ask(&field(1, &[0xff, 0xfe])), probe.clone(), &client)), 3);

        let frame = events::Frame {
            kind: 7,
            document: "/p/a.gbr".into(),
            title: "a.gbr — Gerber Viewer".into(),
            modified: false,
            shown: true,
            files: vec!["/p/a.gbr".into(), "/p/b.drl".into()],
            ..Default::default()
        };
        let sent_frame = frame.clone();
        let req_payload = [field(1, b"/p/a.gbr"), field(1, b"/p/missing.gbr"), vec![16, 1]].concat();

        let worker = std::thread::spawn(move || {
            let reply = open(&ask(&req_payload), probe.clone(), &client);
            let any = part(&reply, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.OpenGerbersResponse"));
            let body = part(any, 2).unwrap();
            assert_eq!(part(body, 1).unwrap(), sent_frame.encode());

            let (mut loaded, mut failed, mut errors) = (vec![], vec![], vec![]);
            plan::fields(body, |key, _, data| match key {
                18 => loaded.push(String::from_utf8(data.to_vec()).unwrap()),
                26 => failed.push(String::from_utf8(data.to_vec()).unwrap()),
                34 => errors.push(String::from_utf8(data.to_vec()).unwrap()),
                _ => {}
            })
            .unwrap();
            assert_eq!(loaded, vec!["/p/a.gbr"]);
            assert_eq!(failed, vec!["/p/missing.gbr"]);
            assert_eq!(errors, vec!["no such file"]);

            // Busy refusal passes through with AS_BUSY (7)
            assert_eq!(status(&open(&ask(&[]), probe, &client)), 7);
        });

        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let req = bridge.drain_requests().pop().unwrap();
        let IpcCommand::Raw { cmd, params } = &req.command else { panic!("expected Raw") };
        assert_eq!(cmd, "embed.open_gerbers");
        assert_eq!(params["files"], json!(["/p/a.gbr", "/p/missing.gbr"]));
        assert_eq!(params["show"], json!(true));
        req.reply_ok(json!({
            "status": 0,
            "frame": frame,
            "loaded": ["/p/a.gbr"],
            "failed": ["/p/missing.gbr"],
            "errors": ["no such file"],
        }));

        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let req2 = bridge.drain_requests().pop().unwrap();
        req2.reply_ok(json!({"status": 7, "error": "busy"}));
        worker.join().unwrap();
    }
}
