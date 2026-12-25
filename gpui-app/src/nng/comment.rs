//! KiCad's `CommentSelection`: the bytes. What is chosen and its picture are
//! `editors::pane::comment`.
use super::*;
use std::time::Duration;

pub(super) const COMMENT: &str = "kiapi.backplane.embed.CommentSelection";
/// `AS_UNIMPLEMENTED`
const UNIMPLEMENTED: u8 = 8;

/// The frame kind (1 the board, 2 the schematic) and whether only a capture is wanted.
fn parse(request: &[u8]) -> Option<(u64, bool)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let (mut kind, mut only) = (0, false);
    plan::fields(raw, |key, value, _| match key {
        8 => kind = value,
        24 => only = value != 0,
        _ => {}
    })?;
    Some((kind, only))
}

fn double(number: u64, value: f64) -> Vec<u8> {
    // As in proto3, nothing for zero.
    if value == 0. { return vec![] }
    let mut out = vec![(number << 3 | 1) as u8];
    out.extend(value.to_le_bytes());
    out
}
fn count(number: u64, value: u64) -> Vec<u8> {
    let (mut out, mut left) = (vec![(number << 3) as u8], value);
    if value == 0 { return vec![] }
    while left > 127 {
        out.push(left as u8 | 128);
        left >>= 7;
    }
    out.push(left as u8);
    out
}
fn text(number: u64, value: &Value) -> Vec<u8> {
    match value.as_str() {
        Some(s) if !s.is_empty() => field(number, s.as_bytes()),
        _ => vec![],
    }
}
fn boxed(number: u64, area: &Value) -> Vec<u8> {
    let Some(sides) = area.as_array() else { return vec![] };
    let sides: Vec<u8> = sides.iter().zip(1..).flat_map(|(v, n)| double(n, v.as_f64().unwrap_or(0.))).collect();
    field(number, &sides)
}

fn encode(comment: &Value, picture: &Value) -> Vec<u8> {
    let list = |key: &str| comment[key].as_array().into_iter().flatten();
    let names: Vec<u8> = [("references", 1), ("nets", 2), ("pins", 3)].iter().flat_map(|(key, n)| list(key).flat_map(|v| text(*n, v))).collect();
    let mut out = field(2, &names);
    for item in list("items") {
        let at = |i: usize| item["at"][i].as_f64().unwrap_or(0.);
        out.extend(field(3, &[
            text(1, &item["kind"]), text(2, &item["id"]), text(3, &item["reference"]), text(4, &item["pin"]),
            text(5, &item["net"]), text(6, &item["layer"]), text(7, &comment["sheet_path"]),
            double(8, at(0)), double(9, at(1)), boxed(10, &item["bounds"]), text(11, &item["value"]),
        ].concat()));
    }
    let on = |key: &str| u64::from(comment[key] == true);
    out.extend([
        count(4, on("truncated")), boxed(5, &comment["bounds"]), count(6, on("empty_selection")), text(7, &comment["sheet_path"]),
        text(8, &picture["path"]), boxed(9, &picture["area"]),
        count(10, picture["width"].as_u64().unwrap_or(0)), count(11, picture["height"].as_u64().unwrap_or(0)),
        // Asked for over the API.
        count(12, 1),
    ].concat());
    out
}

/// `probe` is the engine's answer to a harmless question by the same client: its refusal stands.
pub(super) fn select(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let Some((kind, only)) = parse(request) else {
        return action::refusal(&probe, 3, "Malformed CommentSelection");
    };
    if !matches!(kind, 1 | 2) {
        return action::refusal(&probe, 5, "");
    }
    if !only {
        // The other form pushes an ET_COMMENT, and there is no events socket here.
        return action::refusal(&probe, UNIMPLEMENTED, "CommentSelection: only capture_only is served here");
    }
    let raw = IpcCommand::Raw { cmd: "comment.capture".into(), params: json!({"kind": kind}) };
    match client.call_with(raw, IpcContext::default(), Duration::from_secs(10)) {
        Ok(answer) => match answer["status"].as_u64() {
            Some(0) => {
                // `seq` is 0: no event was made.
                let data = field(2, &encode(&answer["comment"], &answer["picture"]));
                plan::response(&probe, "kiapi.backplane.embed.CommentSelectionResponse", &data)
            }
            Some(status) => action::refusal(&probe, status as u8, answer["error"].as_str().unwrap_or_default()),
            None => action::refusal(&probe, 3, "No answer from the editor"),
        },
        Err(why) => action::refusal(&probe, 3, &why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_capture_is_asked_for_and_written_as_kicads() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let probe = plan::response(&field(2, &[8, 1]), "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |data: &[u8]| field(2, &[field(1, COMMENT.as_bytes()), field(2, data)].concat());
        let status = |reply: &[u8]| part(reply, 2).unwrap()[1];
        // Another editor, no capture, not a message, and a client the engine turns away.
        assert_eq!(status(&select(&ask(&[8, 5, 24, 1]), probe.clone(), &client)), 5);
        assert_eq!(status(&select(&ask(&[8, 1]), probe.clone(), &client)), 8);
        assert_eq!(status(&select(&ask(&[8]), probe.clone(), &client)), 3);
        let denied = field(2, &[8, 6]);
        assert_eq!(select(&ask(&[8, 1, 24, 1]), denied.clone(), &client), denied);
        let request = ask(&[8, 2, 24, 1]);
        let job = std::thread::spawn(move || {
            let made = select(&request, probe.clone(), &client);
            let any = part(&made, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"/kiapi.backplane.embed.CommentSelectionResponse"));
            let comment = part(part(any, 2).unwrap(), 2).unwrap();
            assert_eq!(part(comment, 2).unwrap(), [field(1, b"R1"), field(2, b"GND"), field(3, b"R1.2")].concat());
            let item = part(comment, 3).unwrap();
            assert_eq!(part(item, 1).unwrap(), b"SCH_PIN");
            assert_eq!(part(item, 7).unwrap(), b"main/Power/");
            let mut seen = vec![];
            plan::fields(item, |key, _, data| seen.push((key, data.to_vec()))).unwrap();
            assert!(seen.contains(&(8 << 3 | 1, 1.5f64.to_le_bytes().to_vec())) && !seen.iter().any(|(k, _)| k >> 3 == 9));
            assert_eq!(part(comment, 8).unwrap(), b"/x/comment-1.png");
            let mut whole = vec![];
            plan::fields(comment, |key, value, _| whole.push((key, value))).unwrap();
            assert!(whole.contains(&(10 << 3, 800)) && whole.contains(&(11 << 3, 467)) && whole.contains(&(12 << 3, 1)));
            assert!(!whole.iter().any(|(k, _)| matches!(k >> 3, 4 | 6)));
            assert_eq!(status(&select(&request, probe, &client)), 7);
        });
        let comment = json!({"references": ["R1"], "nets": ["GND"], "pins": ["R1.2"], "sheet_path": "main/Power/", "bounds": [0., 1., 2., 3.],
            "items": [{"kind": "SCH_PIN", "id": "u", "reference": "R1", "pin": "R1.2", "net": "GND", "at": [1.5, 0.], "bounds": [1., 1., 2., 2.]}]});
        for reply in [
            json!({"status": 0, "comment": comment, "picture": {"path": "/x/comment-1.png", "area": [0., 0., 4., 4.], "width": 800, "height": 467}}),
            json!({"status": 7, "error": "busy"}),
        ] {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let env = bridge.drain_requests().pop().unwrap();
            let IpcCommand::Raw { cmd, params } = &env.command else { panic!() };
            assert_eq!((cmd.as_str(), params), ("comment.capture", &json!({"kind": 2})));
            env.reply_ok(reply);
        }
        job.join().unwrap();
    }
}
