//! KiCad's `RunChecks`: the bytes. The check runs asynchronously in `editors::pane`, emits
//! `ET_PROGRESS` (cancellable via `CancelProgress`), and finishes with `ET_CHECKS_DONE`.
use super::*;
use std::time::Duration;

pub(super) const RUN: &str = "kiapi.backplane.embed.RunChecks";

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
}
