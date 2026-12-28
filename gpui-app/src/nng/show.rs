//! KiCad's `ShowFrame` and `SelectItems`: the bytes. What they do is `editors::pane::show_frame`.
//! `ShowFrame` for the field simulator is in `ems`.
use super::*;
use std::time::Duration;

pub(super) const SHOW: &str = "kiapi.backplane.embed.ShowFrame";
pub(super) const HIDE: &str = "kiapi.backplane.embed.HideFrame";
pub(super) const CLOSE: &str = "kiapi.backplane.embed.Close";
pub(super) const SELECT: &str = "kiapi.backplane.embed.SelectItems";

fn words(data: &[u8]) -> Option<String> {
    String::from_utf8(data.to_vec()).ok()
}
/// A `Vector2` in mm.
fn point(raw: &[u8]) -> Option<[f64; 2]> {
    let mut at = [0.; 2];
    plan::fields(raw, |key, value, _| match key {
        8 => at[0] = value as i64 as f64 / 1e6,
        16 => at[1] = value as i64 as f64 / 1e6,
        _ => {}
    })?;
    Some(at)
}
/// The left, top, right and bottom of a `Box2`, or `None` when nothing is in it, as KiCad then takes it for absent.
fn area(raw: &[u8]) -> Option<Option<[f64; 4]>> {
    let [x, y] = point(part(raw, 1).unwrap_or_default())?;
    let [w, h] = point(part(raw, 2).unwrap_or_default())?;
    Some((w > 0. && h > 0.).then_some([x, y, x + w, y + h]))
}

/// The place of the window is not asked for: here the editors share one.
fn show(raw: &[u8]) -> Option<Value> {
    let (mut kind, mut document, mut item, mut focus, mut prewarm) = (0, Some(String::new()), Some(String::new()), false, false);
    plan::fields(raw, |key, value, data| match key {
        8 => kind = value,
        18 => document = words(data),
        26 => item = words(data),
        32 => focus = value != 0,
        72 => prewarm = value != 0,
        _ => {}
    })?;
    Some(json!({"kind": kind, "document": document?, "item": item?, "focus": focus, "prewarm": prewarm}))
}

fn hide(raw: &[u8]) -> Option<Value> {
    let (mut kind, mut window) = (0, 0);
    plan::fields(raw, |key, value, _| match key {
        8 => kind = value,
        16 => window = value,
        _ => {}
    })?;
    Some(json!({"kind": kind, "window": window}))
}

fn close_req(raw: &[u8]) -> Option<Value> {
    let (mut mode, mut kind, mut window) = (0, 0, 0);
    plan::fields(raw, |key, value, _| match key {
        8 => mode = value,
        16 => kind = value,
        24 => window = value,
        _ => {}
    })?;
    Some(json!({"mode": mode, "kind": kind, "window": window}))
}

fn select(raw: &[u8]) -> Option<Value> {
    let (mut kind, mut zoom, mut good) = (0, false, true);
    let (mut references, mut nets, mut pins, mut ids) = (vec![], vec![], vec![], vec![]);
    let (mut at, mut within, mut sheet) = (None, None, String::new());
    plan::fields(raw, |key, value, data| {
        let list = match key {
            8 => return kind = value,
            40 => return zoom = value != 0,
            58 => return match point(data) { Some(p) => at = Some(p), None => good = false },
            66 => return match words(data) { Some(s) => sheet = s, None => good = false },
            74 => return match area(data) { Some(a) => within = a, None => good = false },
            18 => &mut references,
            26 => &mut nets,
            34 => &mut pins,
            50 => &mut ids,
            _ => return,
        };
        match words(if key == 50 { part(data, 1).unwrap_or_default() } else { data }) {
            Some(name) => list.push(name),
            None => good = false,
        }
    })?;
    good.then(|| json!({
        "kind": kind, "references": references, "nets": nets, "pins": pins, "ids": ids,
        "zoom": zoom, "at": at, "within": within, "sheet": sheet,
    }))
}

fn listed<'a>(names: &'a Value, key: &str) -> impl Iterator<Item = &'a str> {
    names[key].as_array().into_iter().flatten().filter_map(Value::as_str)
}
/// KiCad's `ItemNames`.
fn names(of: &Value) -> Vec<u8> {
    let list = |number, key| listed(of, key).flat_map(move |n| field(number, n.as_bytes())).collect::<Vec<u8>>();
    [list(1, "references"), list(2, "nets"), list(3, "pins")].concat()
}

/// `probe` is the engine's answer to a harmless question by the same client: its refusal stands.
pub(super) fn serve(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let raw = part(request, 2).and_then(|any| part(any, 2)).unwrap_or_default();
    let req_kind = kind(request);
    let showing = req_kind == Some(SHOW);
    let hiding = req_kind == Some(HIDE);
    let closing = req_kind == Some(CLOSE);
    let Some(params) = (if showing {
        show(raw)
    } else if hiding {
        hide(raw)
    } else if closing {
        close_req(raw)
    } else {
        select(raw)
    }) else {
        return action::refusal(
            &probe,
            3,
            if showing {
                "Malformed ShowFrame"
            } else if hiding {
                "Malformed HideFrame"
            } else if closing {
                "Malformed Close"
            } else {
                "Malformed SelectItems"
            },
        );
    };
    if showing && !matches!(params["kind"].as_u64(), Some(1..=5 | 7 | 8)) {
        return action::refusal(&probe, 3, "ShowFrame needs one of FK_PCB, FK_SCH, FK_SYMBOL_EDITOR, FK_FOOTPRINT_EDITOR, FK_PCB_3D, FK_GERBVIEW, FK_SIMULATOR or FK_EM_SIMULATOR");
    }
    if (hiding || closing) && params["window"].as_u64().unwrap_or(0) != 0 {
        return action::refusal(&probe, 3, "no such frame");
    }
    if closing && params["mode"].as_u64().unwrap_or(99) > 2 {
        return action::refusal(&probe, 3, "Unknown CloseMode");
    }
    if !showing && !hiding && !closing && !matches!(params["kind"].as_u64(), Some(1 | 2)) {
        return action::refusal(&probe, 5, "SelectItems is for FK_PCB and FK_SCH");
    }
    // The file of an editor that was not open yet may be large.
    let cmd = if showing {
        "frame.show"
    } else if hiding {
        "frame.hide"
    } else if closing {
        "frame.close"
    } else {
        "items.select"
    };
    let answer = match client.call_with(IpcCommand::Raw { cmd: cmd.into(), params }, IpcContext::default(), Duration::from_secs(65)) {
        Ok(answer) => answer,
        Err(why) => return action::refusal(&probe, 9, &why),
    };
    match answer["status"].as_u64() {
        Some(0) if showing => {
            let Ok(frame) = serde_json::from_value::<events::Frame>(answer["frame"].clone()) else {
                return action::refusal(&probe, 9, "No frame from the editor");
            };
            let mut body = field(1, &frame.encode());
            // All frames, which are field 1 of `GetFramesResponse`.
            _ = plan::fields(&client.events().frames(), |key, _, data| if key == 10 { body.extend(field(2, data)) });
            plan::response(&probe, "kiapi.backplane.embed.ShowFrameResponse", &body)
        }
        Some(0) if hiding => {
            let mut body = Vec::new();
            // All frames from Teller, preserving fields 14–16 (canvas_input_ago_ms, tool_busy, tool_name).
            _ = plan::fields(&client.events().frames(), |key, _, data| if key == 10 { body.extend(field(1, data)) });
            plan::response(&probe, "kiapi.backplane.embed.HideFrameResponse", &body)
        }
        Some(0) if closing => {
            let mut body = Vec::new();
            if let Some(raw_list) = answer["modified_raw"].as_array() {
                for item in raw_list {
                    if let Some(bytes) = item.as_array() {
                        let encoded: Vec<u8> = bytes
                            .iter()
                            .filter_map(|v| v.as_u64().and_then(|n| u8::try_from(n).ok()))
                            .collect();
                        body.extend(field(1, &encoded));
                    }
                }
            } else if let Some(list) = answer["modified"].as_array() {
                for item in list {
                    if let Ok(frame) = serde_json::from_value::<events::Frame>(item.clone()) {
                        body.extend(field(1, &frame.encode()));
                    }
                }
            }
            body.extend(events::count(2, (answer["exiting"] == true).into()));
            plan::response(&probe, "kiapi.backplane.embed.CloseResponse", &body)
        }
        Some(0) => {
            let lost = listed(&answer, "ids_not_found").flat_map(|id| field(4, &field(1, id.as_bytes())));
            let mut body = [field(1, &names(&answer["found"])), field(2, &names(&answer["not_found"])), events::count(3, answer["kind"].as_u64().unwrap_or(0))].concat();
            body.extend(lost);
            plan::response(&probe, "kiapi.backplane.embed.SelectItemsResponse", &body)
        }
        Some(status) => action::refusal(&probe, status as u8, answer["error"].as_str().unwrap_or_default()),
        None => action::refusal(&probe, 9, "No answer from the editor"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(number: u64, value: i64) -> Vec<u8> {
        events::count(number, value as u64)
    }

    #[test]
    fn requests_are_read_whole_or_not_at_all() {
        let raw = [int(1, 2), field(2, b"/a/b.kicad_sch"), field(3, b"R1"), int(4, 1), int(5, -30), int(7, 800), int(9, 1)].concat();
        assert_eq!(show(&raw).unwrap(), json!({"kind": 2, "document": "/a/b.kicad_sch", "item": "R1", "focus": true, "prewarm": true}));
        assert!(show(&field(3, &[255])).is_none() && show(&[8]).is_none());

        let spot = |x, y| [int(1, x), int(2, y)].concat();
        let raw = [
            int(1, 1), field(2, b"R1"), field(2, b"R2"), field(3, b"GND"), field(4, b"U3.4"), int(5, 1), field(6, &field(1, b"id")),
            field(7, &spot(-1_500_000, 2_000_000)), field(8, b"/s"), field(9, &[field(1, &spot(0, -1_000_000)), field(2, &spot(3_000_000, 4_000_000))].concat()),
        ].concat();
        assert_eq!(select(&raw).unwrap(), json!({
            "kind": 1, "references": ["R1", "R2"], "nets": ["GND"], "pins": ["U3.4"], "ids": ["id"],
            "zoom": true, "at": [-1.5, 2.0], "within": [0.0, -1.0, 3.0, 3.0], "sheet": "/s",
        }));
        // The origin is a place, a box without a size is none.
        let read = select(&[field(7, &[]), field(9, &field(1, &spot(1, 1)))].concat()).unwrap();
        assert_eq!((&read["at"], &read["within"]), (&json!([0.0, 0.0]), &Value::Null));
        for bad in [field(2, &[255]), field(6, &field(1, &[255])), field(7, &[8]), field(9, &field(2, &[8]))] {
            assert!(select(&bad).is_none());
        }
    }

    #[test]
    fn the_editor_is_asked_and_its_answer_comes_back() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let probe = plan::response(&field(2, &[8, 1]), "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |name: &str, data: &[u8]| field(2, &[field(1, name.as_bytes()), field(2, data)].concat());
        let status = |reply: &[u8]| part(reply, 2).unwrap()[1];
        let denied = field(2, &[8, 6]);
        assert_eq!(serve(&ask(SHOW, &[8, 1]), denied.clone(), &client), denied);
        for (name, data, code) in [
            (SHOW, &[8, 6][..], 3),
            (SHOW, &[], 3),
            (SHOW, &[8], 3),
            (HIDE, &[8], 3),
            (HIDE, &[8, 7, 16, 42], 3),
            (CLOSE, &[8], 3),
            (CLOSE, &[8, 9], 3),
            (CLOSE, &[8, 0, 16, 1, 24, 99], 3),
            (SELECT, &[8, 3], 5),
            (SELECT, &[8], 3),
        ] {
            assert_eq!(status(&serve(&ask(name, data), probe.clone(), &client)), code);
        }
        let frame = events::Frame { kind: 5, document: "/a.kicad_pcb".into(), title: "a".into(), modified: false, shown: true, ..Default::default() };
        let hidden = events::Frame { kind: 7, document: "/a.gbr".into(), title: "a.gbr — Gerber Viewer".into(), modified: false, shown: false, files: vec!["/a.gbr".into()], ..Default::default() };
        let untouched_pcb = events::Frame { kind: 1, document: "/a.kicad_pcb".into(), title: "a — PCB Editor".into(), modified: false, shown: true, ..Default::default() };
        let teller = events::Teller::new(bridge.events().clone());
        teller.frames(vec![untouched_pcb.clone(), hidden.clone()]);
        let untouched_pcb_raw = teller.encode_frame(&untouched_pcb);
        let sent = frame.clone();
        let worker = std::thread::spawn(move || {
            let reply = serve(&ask(SHOW, &[8, 5]), probe.clone(), &client);
            let any = part(&reply, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.ShowFrameResponse"));
            assert_eq!(part(part(any, 2).unwrap(), 1).unwrap(), sent.encode());
            assert_eq!(status(&serve(&ask(SHOW, &[8, 1]), probe.clone(), &client)), 7);
            let reply = serve(&ask(HIDE, &[8, 7]), probe.clone(), &client);
            let any = part(&reply, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.HideFrameResponse"));
            let mut hide_frames = Vec::new();
            plan::fields(part(any, 2).unwrap(), |key, _, data| if key == 10 { hide_frames.push(data.to_vec()); }).unwrap();
            assert_eq!(hide_frames.len(), 2);
            // Untouched PCB frame preserves field 14 (canvas_input_ago_ms = u64::MAX).
            let mut idle = None;
            plan::fields(&hide_frames[0], |key, value, _| if key == (14 << 3) { idle = Some(value); }).unwrap();
            assert_eq!(idle, Some(u64::MAX));
            assert_eq!(status(&serve(&ask(HIDE, &[8, 0]), probe.clone(), &client)), 3);
            let reply = serve(&ask(CLOSE, &[8, 2, 16, 0]), probe.clone(), &client);
            let any = part(&reply, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.CloseResponse"));
            let close_body = part(any, 2).unwrap();
            let mut modified_frames = Vec::new();
            let mut exiting = 0;
            plan::fields(close_body, |key, value, data| match key {
                10 => modified_frames.push(data.to_vec()),
                16 => exiting = value,
                _ => {}
            }).unwrap();
            assert_eq!(modified_frames.len(), 1);
            let mut close_idle = None;
            plan::fields(&modified_frames[0], |key, value, _| if key == (14 << 3) { close_idle = Some(value); }).unwrap();
            assert_eq!(close_idle, Some(u64::MAX));
            assert_eq!(exiting, 1);
            assert_eq!(status(&serve(&ask(CLOSE, &[8, 0, 16, 1]), probe.clone(), &client)), 3);
            let reply = serve(&ask(SELECT, &[8, 2]), probe.clone(), &client);
            let any = part(&reply, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.SelectItemsResponse"));
            let body = [field(1, &[field(1, b"R1"), field(3, b"U1.2")].concat()), field(2, &field(2, b"X")), vec![24, 2], field(4, &field(1, b"id"))].concat();
            assert_eq!(part(any, 2).unwrap(), body);
        });
        for (name, reply) in [
            ("frame.show", json!({"status": 0, "frame": frame})),
            ("frame.show", json!({"status": 7, "error": "busy"})),
            ("frame.hide", json!({"status": 0})),
            ("frame.hide", json!({"status": 3, "error": "no such frame"})),
            ("frame.close", json!({"status": 0, "modified_raw": [untouched_pcb_raw], "exiting": true})),
            ("frame.close", json!({"status": 3, "error": "unsaved changes in 'a — PCB Editor'"})),
            ("items.select", json!({"status": 0, "kind": 2, "found": {"references": ["R1"], "pins": ["U1.2"]}, "not_found": {"nets": ["X"]}, "ids_not_found": ["id"]})),
        ] {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let env = bridge.drain_requests().pop().unwrap();
            let IpcCommand::Raw { cmd, .. } = &env.command else { panic!() };
            assert_eq!(cmd, name);
            env.reply_ok(reply);
        }
        worker.join().unwrap();
    }
}
