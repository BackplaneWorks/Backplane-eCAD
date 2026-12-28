//! KiCad's `RunChecks`: the bytes. The check runs asynchronously in `editors::pane`, emits
//! `ET_PROGRESS` (cancellable via `CancelProgress`), and finishes with `ET_CHECKS_DONE`.
use super::*;
use std::time::Duration;

pub(super) const RUN: &str = "kiapi.backplane.embed.RunChecks";
pub(super) const MARKERS: &str = "kiapi.backplane.embed.GetMarkers";
pub(super) const SET_HOST_MARKERS: &str = "kiapi.backplane.embed.SetHostMarkers";
pub(super) const CLICK_MARKER: &str = "kiapi.backplane.embed.ClickMarker";

/// `(frame_kind, include_host)`.
fn parse_markers(request: &[u8]) -> Option<(u64, bool)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let (mut kind, mut include_host) = (0, false);
    plan::fields(raw, |key, value, _| match key {
        8 => kind = value,
        16 => include_host = value != 0,
        _ => {}
    })?;
    Some((kind, include_host))
}

pub(crate) fn encode_marker(m: &Value) -> Vec<u8> {
    let mut out = vec![];
    if let Some(t) = m["type"].as_str() {
        out.extend(events::text(1, t));
    }
    if let Some(s) = m["severity"].as_str() {
        out.extend(events::text(2, s));
    }
    if m["excluded"].as_bool().unwrap_or(false) {
        out.extend(events::count(3, 1));
    }
    if let Some(msg) = m["message"].as_str() {
        out.extend(events::text(4, msg));
    }
    let x_nm = m["x_nm"].as_i64().unwrap_or(0);
    let y_nm = m["y_nm"].as_i64().unwrap_or(0);
    let pos = [events::count(1, x_nm as u64), events::count(2, y_nm as u64)].concat();
    out.extend(field(5, &pos));
    for uuid in m["items"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        if !uuid.is_empty() {
            out.extend(field(6, &events::text(1, uuid)));
        }
    }
    if let Some(sheet) = m["sheet_path"].as_str() {
        out.extend(events::text(7, sheet));
    }
    if let Some(host) = m["host"].as_object() {
        let mut href = vec![];
        if let Some(s) = host.get("set").and_then(Value::as_str) {
            href.extend(events::text(1, s));
        }
        if let Some(id) = host.get("id").and_then(Value::as_str) {
            href.extend(events::text(2, id));
        }
        out.extend(field(8, &href));
    }
    if let Some(id) = m["id"].as_str().filter(|s| !s.is_empty()) {
        out.extend(field(9, &events::text(1, id)));
    }
    if let Some(rule) = m["rule"].as_str() {
        out.extend(events::text(10, rule));
    }
    if let Some(layer) = m["layer"].as_str() {
        out.extend(events::text(11, layer));
    }
    for detail in m["items_detail"].as_array().into_iter().flatten() {
        let mut item = vec![];
        if let Some(uuid) = detail["uuid"].as_str().filter(|u| !u.is_empty()) {
            item.extend(field(1, &events::text(1, uuid)));
        }
        if let Some(desc) = detail["description"].as_str().filter(|d| !d.is_empty()) {
            item.extend(events::text(2, desc));
        }
        let ix = detail["x_nm"].as_i64().unwrap_or(0);
        let iy = detail["y_nm"].as_i64().unwrap_or(0);
        let ipos = [events::count(1, ix as u64), events::count(2, iy as u64)].concat();
        item.extend(field(3, &ipos));
        if let Some(sp) = detail["sheet_path"].as_str().filter(|s| !s.is_empty()) {
            item.extend(events::text(4, sp));
        }
        out.extend(field(12, &item));
    }
    if let Some(group) = m["group"].as_str() {
        out.extend(events::text(13, group));
    }
    if let Some(comment) = m["comment"].as_str() {
        out.extend(events::text(14, comment));
    }
    if let Some(unresolved) = m["unresolved_sheet_path"].as_str() {
        out.extend(events::text(15, unresolved));
    }
    out
}

/// `kiapi.backplane.embed.GetMarkers`. `probe` is the engine's auth check: its refusal stands.
pub(super) fn markers(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let Some((kind, include_host)) = parse_markers(request) else {
        return action::refusal(&probe, 3, "Malformed GetMarkers");
    };
    if kind != 1 && kind != 2 {
        return action::refusal(&probe, 5, "");
    }
    let raw = IpcCommand::Raw {
        cmd: "checks.markers".into(),
        params: json!({
            "kind": kind,
            "include_host": include_host,
        }),
    };
    match client.call_with(raw, IpcContext::default(), Duration::from_secs(10)) {
        Ok(answer) => match answer["status"].as_u64() {
            Some(0) => {
                let mut body = vec![];
                for m in answer["markers"].as_array().into_iter().flatten() {
                    body.extend(field(1, &encode_marker(m)));
                }
                plan::response(&probe, "kiapi.backplane.embed.GetMarkersResponse", &body)
            }
            Some(status) => action::refusal(&probe, status as u8, answer["error"].as_str().unwrap_or_default()),
            None => action::refusal(&probe, 9, "No answer from the editor"),
        },
        Err(why) => action::refusal(&probe, 9, &why),
    }
}

/// Parse one `kiapi.backplane.embed.HostMarker`.
fn parse_host_marker(raw: &[u8]) -> Option<Value> {
    let (mut id, mut title, mut detail, mut sheet_path, mut layer) =
        (String::new(), String::new(), String::new(), String::new(), String::new());
    let mut severity = 0u64;
    let (mut has_at_nm, mut x_nm, mut y_nm) = (false, 0i64, 0i64);
    let mut items: Vec<String> = Vec::new();
    let mut ok = true;
    plan::fields(raw, |key, value, data| match key {
        10 => match std::str::from_utf8(data) {
            Ok(s) => id = s.to_owned(),
            Err(_) => ok = false,
        },
        18 => match std::str::from_utf8(data) {
            Ok(s) => title = s.to_owned(),
            Err(_) => ok = false,
        },
        24 => severity = value,
        34 => {
            has_at_nm = true;
            if plan::fields(data, |vk, vv, _| match vk {
                8 => x_nm = vv as i64,
                16 => y_nm = vv as i64,
                _ => {}
            })
            .is_none()
            {
                ok = false;
            }
        }
        42 => {
            let mut uuid = String::new();
            let parsed = plan::fields(data, |uk, _, ud| {
                if uk == 10 {
                    match std::str::from_utf8(ud) {
                        Ok(s) => uuid = s.to_owned(),
                        Err(_) => ok = false,
                    }
                }
            });
            if parsed.is_none() {
                ok = false;
            } else if !uuid.is_empty() {
                items.push(uuid);
            }
        }
        50 => match std::str::from_utf8(data) {
            Ok(s) => sheet_path = s.to_owned(),
            Err(_) => ok = false,
        },
        58 => match std::str::from_utf8(data) {
            Ok(s) => detail = s.to_owned(),
            Err(_) => ok = false,
        },
        66 => match std::str::from_utf8(data) {
            Ok(s) => layer = s.to_owned(),
            Err(_) => ok = false,
        },
        _ => {}
    })?;
    if !ok {
        return None;
    }
    Some(json!({
        "id": id,
        "title": title,
        "severity": severity,
        "has_at_nm": has_at_nm,
        "x_nm": x_nm,
        "y_nm": y_nm,
        "items": items,
        "sheet_path": sheet_path,
        "detail": detail,
        "layer": layer,
    }))
}

/// `(frame_kind, set, markers)`.
fn parse_set_host_markers(request: &[u8]) -> Option<(u64, String, Vec<Value>)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let mut kind = 0u64;
    let mut set = String::new();
    let mut markers = Vec::new();
    let mut ok = true;
    plan::fields(raw, |key, value, data| match key {
        8 => kind = value,
        18 => match std::str::from_utf8(data) {
            Ok(s) => set = s.to_owned(),
            Err(_) => ok = false,
        },
        26 => match parse_host_marker(data) {
            Some(m) => markers.push(m),
            None => ok = false,
        },
        _ => {}
    })?;
    ok.then_some((kind, set, markers))
}

/// `kiapi.backplane.embed.SetHostMarkers`. `probe` is the engine's auth check: its refusal stands.
pub(super) fn set_host_markers(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let Some((kind, set, markers)) = parse_set_host_markers(request) else {
        return action::refusal(&probe, 3, "Malformed SetHostMarkers");
    };
    if kind != 1 && kind != 2 {
        return action::refusal(&probe, 5, "");
    }
    let raw = IpcCommand::Raw {
        cmd: "checks.set_host_markers".into(),
        params: json!({
            "kind": kind,
            "set": set,
            "markers": markers,
        }),
    };
    match client.call_with(raw, IpcContext::default(), Duration::from_secs(10)) {
        Ok(answer) => match answer["status"].as_u64() {
            Some(0) => {
                let count = answer["count"].as_u64().unwrap_or(0);
                plan::response(&probe, "kiapi.backplane.embed.SetHostMarkersResponse", &events::count(1, count))
            }
            Some(status) => action::refusal(&probe, status as u8, answer["error"].as_str().unwrap_or_default()),
            None => action::refusal(&probe, 9, "No answer from the editor"),
        },
        Err(why) => action::refusal(&probe, 9, &why),
    }
}

/// `(frame_kind, marker_id, zoom, has_host, host_set, host_id)`.
fn parse_click_marker(request: &[u8]) -> Option<(u64, String, bool, bool, String, String)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let (mut kind, mut zoom, mut has_host) = (0u64, false, false);
    let (mut marker, mut host_set, mut host_id) = (String::new(), String::new(), String::new());
    let mut ok = true;
    plan::fields(raw, |key, value, data| match key {
        8 => kind = value,
        18 => {
            if plan::fields(data, |uk, _, ud| {
                if uk == 10 {
                    match std::str::from_utf8(ud) {
                        Ok(s) => marker = s.to_owned(),
                        Err(_) => ok = false,
                    }
                }
            })
            .is_none()
            {
                ok = false;
            }
        }
        24 => zoom = value != 0,
        34 => {
            has_host = true;
            if plan::fields(data, |hk, _, hd| match hk {
                10 => match std::str::from_utf8(hd) {
                    Ok(s) => host_set = s.to_owned(),
                    Err(_) => ok = false,
                },
                18 => match std::str::from_utf8(hd) {
                    Ok(s) => host_id = s.to_owned(),
                    Err(_) => ok = false,
                },
                _ => {}
            })
            .is_none()
            {
                ok = false;
            }
        }
        _ => {}
    })?;
    ok.then_some((kind, marker, zoom, has_host, host_set, host_id))
}

/// `kiapi.backplane.embed.ClickMarker`. `probe` is the engine's auth check: its refusal stands.
pub(super) fn click_marker(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let Some((kind, marker, zoom, has_host, host_set, host_id)) = parse_click_marker(request) else {
        return action::refusal(&probe, 3, "Malformed ClickMarker");
    };
    if kind != 1 && kind != 2 {
        return action::refusal(&probe, 5, "");
    }
    let raw = IpcCommand::Raw {
        cmd: "checks.click_marker".into(),
        params: json!({
            "kind": kind,
            "marker": marker,
            "zoom": zoom,
            "has_host": has_host,
            "host_set": host_set,
            "host_id": host_id,
        }),
    };
    match client.call_with(raw, IpcContext::default(), Duration::from_secs(10)) {
        Ok(answer) => match answer["status"].as_u64() {
            Some(0) => {
                let seq = answer["event_seq"].as_u64().unwrap_or(0);
                plan::response(&probe, "kiapi.backplane.embed.ClickMarkerResponse", &events::count(1, seq))
            }
            Some(status) => action::refusal(&probe, status as u8, answer["error"].as_str().unwrap_or_default()),
            None => action::refusal(&probe, 9, "No answer from the editor"),
        },
        Err(why) => action::refusal(&probe, 9, &why),
    }
}

/// `(frame_kind, refill_zones, parity, min_canvas_idle_ms)`.
fn parse(request: &[u8]) -> Option<(u64, bool, bool, u64)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let (mut kind, mut refill_zones, mut parity, mut min_canvas_idle_ms) = (0, false, false, 0);
    plan::fields(raw, |key, value, _| match key {
        8 => kind = value,
        16 => refill_zones = value != 0,
        24 => parity = value != 0,
        32 => min_canvas_idle_ms = value,
        _ => {}
    })?;
    Some((kind, refill_zones, parity, min_canvas_idle_ms))
}

/// `probe` is the engine's answer to a harmless question by the same client: its refusal stands.
pub(super) fn run(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let Some((kind, refill_zones, parity, min_canvas_idle_ms)) = parse(request) else {
        return action::refusal(&probe, 3, "Malformed RunChecks");
    };
    if kind != 1 && kind != 2 {
        return action::refusal(&probe, 3, "RunChecks requires frame kind FK_PCB (1) or FK_SCH (2)");
    }
    let raw = IpcCommand::Raw {
        cmd: "checks.run".into(),
        params: json!({
            "kind": kind,
            "refill_zones": refill_zones,
            "parity": parity,
            "min_canvas_idle_ms": min_canvas_idle_ms,
        }),
    };
    match client.call_with(raw, IpcContext::default(), Duration::from_secs(10)) {
        Ok(answer) => match answer["status"].as_u64() {
            Some(0) => {
                let id = answer["progress_id"].as_u64().unwrap_or(0);
                plan::response(&probe, "kiapi.backplane.embed.RunChecksResponse", &events::count(1, id))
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
    fn run_checks_starts_a_progress_job_and_forwards_options_and_refusals() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let probe = plan::response(&field(2, &[8, 1]), "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |data: &[u8]| field(2, &[field(1, RUN.as_bytes()), field(2, data)].concat());
        let status = |reply: &[u8]| part(reply, 2).unwrap()[1];

        // Engine auth refusal stands.
        let denied = field(2, &[8, 6]);
        assert_eq!(run(&ask(&[8, 1]), denied.clone(), &client), denied);
        // Malformed protobuf and unsupported frame kinds are refused before reaching the pane.
        assert_eq!(status(&run(&ask(&[8]), probe.clone(), &client)), 3);
        assert_eq!(status(&run(&ask(&[8, 3]), probe.clone(), &client)), 3);
        assert_eq!(status(&run(&ask(&[]), probe.clone(), &client)), 3);

        let worker = std::thread::spawn(move || {
            let ok = run(&ask(&[8, 1, 16, 1, 24, 1, 32, 50]), probe.clone(), &client);
            let any = part(&ok, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.RunChecksResponse"));
            assert_eq!(crate::engine::agents::number(part(any, 2).unwrap(), 1), 7);

            let busy = run(&ask(&[8, 2]), probe.clone(), &client);
            assert_eq!(status(&busy), 7);
        });

        for (expected, reply) in [
            (
                json!({"kind": 1, "refill_zones": true, "parity": true, "min_canvas_idle_ms": 50}),
                json!({"status": 0, "progress_id": 7}),
            ),
            (
                json!({"kind": 2, "refill_zones": false, "parity": false, "min_canvas_idle_ms": 0}),
                json!({"status": 7, "error": "ERC is already running"}),
            ),
        ] {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let env = bridge.drain_requests().pop().unwrap();
            let IpcCommand::Raw { cmd, params } = &env.command else { panic!() };
            assert_eq!((cmd.as_str(), params), ("checks.run", &expected));
            env.reply_ok(reply);
        }
        worker.join().unwrap();
    }

    #[test]
    fn get_markers_encodes_markers_including_negative_nm_and_unhandled_frames() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let probe = plan::response(&field(2, &[8, 1]), "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |data: &[u8]| field(2, &[field(1, MARKERS.as_bytes()), field(2, data)].concat());
        let status = |reply: &[u8]| part(reply, 2).unwrap()[1];

        let denied = field(2, &[8, 6]);
        assert_eq!(markers(&ask(&[8, 1]), denied.clone(), &client), denied);
        assert_eq!(status(&markers(&ask(&[8]), probe.clone(), &client)), 3);
        // Missing or non-PCB/SCH frame kinds answer AS_UNHANDLED (5).
        assert_eq!(status(&markers(&ask(&[]), probe.clone(), &client)), 5);
        assert_eq!(status(&markers(&ask(&[8, 3]), probe.clone(), &client)), 5);

        let worker = std::thread::spawn(move || {
            let ok = markers(&ask(&[8, 1, 16, 1]), probe.clone(), &client);
            let any = part(&ok, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.GetMarkersResponse"));
            let mut got = vec![];
            plan::fields(part(any, 2).unwrap_or_default(), |k, _, d| if k == 10 { got.push(d.to_vec()) }).unwrap();
            assert_eq!(got.len(), 3);
            assert_eq!(part(&got[0], 2).unwrap(), b"error");
            assert_eq!(part(&got[0], 4).unwrap(), b"Clearance violation");
            let pos0 = part(&got[0], 5).unwrap();
            assert_eq!(crate::engine::agents::number(pos0, 1) as i64, -12_500_000);
            assert_eq!(crate::engine::agents::number(pos0, 2) as i64, 4_200_000);
            assert_eq!(part(part(&got[0], 6).unwrap(), 1).unwrap(), b"u-1");
            assert_eq!(part(&got[0], 10).unwrap(), b"HV");
            assert_eq!(part(&got[0], 11).unwrap(), b"F.Cu");
            let detail0 = part(&got[0], 12).unwrap();
            assert_eq!(part(part(detail0, 1).unwrap(), 1).unwrap(), b"u-1");
            assert_eq!(part(detail0, 2).unwrap(), b"Track on F.Cu");
            let dpos0 = part(detail0, 3).unwrap();
            assert_eq!(crate::engine::agents::number(dpos0, 1) as i64, 300);
            assert_eq!(crate::engine::agents::number(dpos0, 2) as i64, 400);
            assert_eq!(part(&got[0], 13).unwrap(), b"violation");

            assert_eq!(part(&got[1], 2).unwrap(), b"exclusion");
            assert_eq!(crate::engine::agents::number(&got[1], 3), 1);
            assert_eq!(part(&got[1], 13).unwrap(), b"unconnected");
            assert_eq!(part(&got[1], 14).unwrap(), b"waived");
            assert_eq!(part(&got[2], 1).unwrap(), b"host");
            assert_eq!(part(&got[2], 2).unwrap(), b"warning");
            assert_eq!(part(&got[2], 4).unwrap(), b"Check thermal via");
            let href = part(&got[2], 8).unwrap();
            assert_eq!(part(href, 1).unwrap(), b"review");
            assert_eq!(part(href, 2).unwrap(), b"f-42");

            // Absent schematic frame answers AS_UNHANDLED (5).
            let absent = markers(&ask(&[8, 2]), probe.clone(), &client);
            assert_eq!(status(&absent), 5);
        });

        for (expected, reply) in [
            (
                json!({"kind": 1, "include_host": true}),
                json!({
                    "status": 0,
                    "markers": [
                        {"type": "clearance", "severity": "error", "excluded": false, "message": "Clearance violation", "x_nm": -12500000, "y_nm": 4200000, "items": ["u-1"], "items_detail": [{"uuid": "u-1", "description": "Track on F.Cu", "x_nm": 300, "y_nm": 400, "sheet_path": ""}], "rule": "HV", "layer": "F.Cu", "group": "violation"},
                        {"type": "", "severity": "exclusion", "excluded": true, "message": "Unrouted", "x_nm": 0, "y_nm": 0, "group": "unconnected", "comment": "waived"},
                        {"type": "host", "severity": "warning", "message": "Check thermal via", "x_nm": 1000000, "y_nm": 2000000, "items": ["u-2"], "layer": "F.Cu", "host": {"set": "review", "id": "f-42"}}
                    ]
                }),
            ),
            (
                json!({"kind": 2, "include_host": false}),
                json!({"status": 5, "error": ""}),
            ),
        ] {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let env = bridge.drain_requests().pop().unwrap();
            let IpcCommand::Raw { cmd, params } = &env.command else { panic!() };
            assert_eq!((cmd.as_str(), params), ("checks.markers", &expected));
            env.reply_ok(reply);
        }
        worker.join().unwrap();
    }

    #[test]
    fn set_host_markers_decodes_markers_distinguishes_zero_at_nm_and_handles_refusals() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let probe = plan::response(&field(2, &[8, 1]), "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |data: &[u8]| field(2, &[field(1, SET_HOST_MARKERS.as_bytes()), field(2, data)].concat());
        let status = |reply: &[u8]| part(reply, 2).unwrap()[1];

        let denied = field(2, &[8, 6]);
        assert_eq!(set_host_markers(&ask(&[8, 1]), denied.clone(), &client), denied);
        assert_eq!(status(&set_host_markers(&ask(&[8]), probe.clone(), &client)), 3);
        assert_eq!(status(&set_host_markers(&ask(&[]), probe.clone(), &client)), 5);
        assert_eq!(status(&set_host_markers(&ask(&[8, 3]), probe.clone(), &client)), 5);

        let m_zero_at = [
            events::text(1, "id-origin"),
            events::text(2, "Origin"),
            events::count(3, 2),
            field(4, &[]), // present at_nm with default (0, 0)
            events::text(8, "F.Cu"),
        ]
        .concat();
        let m_by_item = [
            events::text(1, "id-item"),
            events::text(2, "Pad check"),
            events::count(3, 1),
            field(5, &events::text(1, "11111111-2222-3333-4444-555555555555")),
            events::text(6, "/root/sub"),
            events::text(7, "More detail"),
        ]
        .concat();
        let req_set = [
            events::count(1, 1),
            events::text(2, "review"),
            field(3, &m_zero_at),
            field(3, &m_by_item),
        ]
        .concat();
        let req_clear = [events::count(1, 2), events::text(2, "review")].concat();

        let worker = std::thread::spawn(move || {
            let ok = set_host_markers(&ask(&req_set), probe.clone(), &client);
            let any = part(&ok, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.SetHostMarkersResponse"));
            assert_eq!(crate::engine::agents::number(part(any, 2).unwrap(), 1), 2);

            let cleared = set_host_markers(&ask(&req_clear), probe.clone(), &client);
            let any = part(&cleared, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.SetHostMarkersResponse"));
            assert_eq!(crate::engine::agents::number(part(any, 2).unwrap_or_default(), 1), 0);
        });

        for (expected, reply) in [
            (
                json!({
                    "kind": 1,
                    "set": "review",
                    "markers": [
                        {
                            "id": "id-origin",
                            "title": "Origin",
                            "severity": 2,
                            "has_at_nm": true,
                            "x_nm": 0,
                            "y_nm": 0,
                            "items": [],
                            "sheet_path": "",
                            "detail": "",
                            "layer": "F.Cu",
                        },
                        {
                            "id": "id-item",
                            "title": "Pad check",
                            "severity": 1,
                            "has_at_nm": false,
                            "x_nm": 0,
                            "y_nm": 0,
                            "items": ["11111111-2222-3333-4444-555555555555"],
                            "sheet_path": "/root/sub",
                            "detail": "More detail",
                            "layer": "",
                        },
                    ],
                }),
                json!({"status": 0, "count": 2}),
            ),
            (
                json!({"kind": 2, "set": "review", "markers": []}),
                json!({"status": 0, "count": 0}),
            ),
        ] {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let env = bridge.drain_requests().pop().unwrap();
            let IpcCommand::Raw { cmd, params } = &env.command else { panic!() };
            assert_eq!((cmd.as_str(), params), ("checks.set_host_markers", &expected));
            env.reply_ok(reply);
        }
        worker.join().unwrap();
    }

    #[test]
    fn click_marker_decodes_host_and_drc_refs_and_forwards_refusals() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let probe = plan::response(&field(2, &[8, 1]), "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |data: &[u8]| field(2, &[field(1, CLICK_MARKER.as_bytes()), field(2, data)].concat());
        let status = |reply: &[u8]| part(reply, 2).unwrap()[1];

        let denied = field(2, &[8, 6]);
        assert_eq!(click_marker(&ask(&[8, 1]), denied.clone(), &client), denied);
        assert_eq!(status(&click_marker(&ask(&[8]), probe.clone(), &client)), 3);
        assert_eq!(status(&click_marker(&ask(&[]), probe.clone(), &client)), 5);
        assert_eq!(status(&click_marker(&ask(&[8, 3]), probe.clone(), &client)), 5);

        let req_host = [
            events::count(1, 1),
            events::count(3, 1),
            field(4, &[events::text(1, "review"), events::text(2, "f-7")].concat()),
        ]
        .concat();
        let req_drc = [
            events::count(1, 2),
            field(2, &events::text(1, "11111111-2222-3333-4444-555555555555")),
        ]
        .concat();

        let worker = std::thread::spawn(move || {
            let ok = click_marker(&ask(&req_host), probe.clone(), &client);
            let any = part(&ok, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"embed.ClickMarkerResponse"));
            assert_eq!(crate::engine::agents::number(part(any, 2).unwrap(), 1), 42);

            let miss = click_marker(&ask(&req_drc), probe.clone(), &client);
            assert_eq!(status(&miss), 3);
        });

        for (expected, reply) in [
            (
                json!({
                    "kind": 1,
                    "marker": "",
                    "zoom": true,
                    "has_host": true,
                    "host_set": "review",
                    "host_id": "f-7",
                }),
                json!({"status": 0, "event_seq": 42}),
            ),
            (
                json!({
                    "kind": 2,
                    "marker": "11111111-2222-3333-4444-555555555555",
                    "zoom": false,
                    "has_host": false,
                    "host_set": "",
                    "host_id": "",
                }),
                json!({"status": 3, "error": "ClickMarker: no marker 11111111-2222-3333-4444-555555555555 in the schematic editor"}),
            ),
        ] {
            rx.recv_timeout(Duration::from_secs(3)).unwrap();
            let env = bridge.drain_requests().pop().unwrap();
            let IpcCommand::Raw { cmd, params } = &env.command else { panic!() };
            assert_eq!((cmd.as_str(), params), ("checks.click_marker", &expected));
            env.reply_ok(reply);
        }
        worker.join().unwrap();
    }
}
