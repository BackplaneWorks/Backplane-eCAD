//! KiCad's `kiapi.backplane.embed.SetChrome`: show or hide editor chrome
//! (menubar, top toolbar, side toolbars, status bar) live across all panes.
use super::*;
use std::time::Duration;

pub(super) const SET: &str = "kiapi.backplane.embed.SetChrome";

/// Visibility of editor chrome elements. Defaults to all shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Chrome {
    pub menubar: bool,
    pub top_toolbar: bool,
    pub side_toolbars: bool,
    pub status_bar: bool,
}

impl Default for Chrome {
    fn default() -> Self {
        Self {
            menubar: true,
            top_toolbar: true,
            side_toolbars: true,
            status_bar: true,
        }
    }
}

/// Optional patch decoded from `SetChrome`: `None` keeps the current value.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChromePatch {
    pub menubar: Option<bool>,
    pub top_toolbar: Option<bool>,
    pub side_toolbars: Option<bool>,
    pub status_bar: Option<bool>,
}

impl Chrome {
    pub(crate) fn apply(&mut self, patch: ChromePatch) {
        if let Some(v) = patch.menubar {
            self.menubar = v;
        }
        if let Some(v) = patch.top_toolbar {
            self.top_toolbar = v;
        }
        if let Some(v) = patch.side_toolbars {
            self.side_toolbars = v;
        }
        if let Some(v) = patch.status_bar {
            self.status_bar = v;
        }
    }
}

fn parse(request: &[u8]) -> Option<ChromePatch> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let mut patch = ChromePatch::default();
    plan::fields(raw, |key, value, _| match key {
        8 => patch.menubar = Some(value != 0),
        16 => patch.top_toolbar = Some(value != 0),
        24 => patch.side_toolbars = Some(value != 0),
        32 => patch.status_bar = Some(value != 0),
        _ => {}
    })?;
    Some(patch)
}

fn encode_response(chrome: Chrome) -> Vec<u8> {
    [
        events::count(1, u64::from(chrome.menubar)),
        events::count(2, u64::from(chrome.top_toolbar)),
        events::count(3, u64::from(chrome.side_toolbars)),
        events::count(4, u64::from(chrome.status_bar)),
    ]
    .concat()
}

pub(super) fn set(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let Some(patch) = parse(request) else {
        return action::refusal(&probe, 3, "Malformed SetChrome");
    };
    let raw = IpcCommand::Raw {
        cmd: "embed.set_chrome".into(),
        params: json!({
            "menubar": patch.menubar,
            "top_toolbar": patch.top_toolbar,
            "side_toolbars": patch.side_toolbars,
            "status_bar": patch.status_bar,
        }),
    };
    match client.call_with(raw, IpcContext::default(), Duration::from_secs(10)) {
        Ok(answer) => {
            if let Some(status) = answer["status"].as_u64()
                && status != 0
            {
                return action::refusal(
                    &probe,
                    status as u8,
                    answer["error"].as_str().unwrap_or_default(),
                );
            }
            let chrome = Chrome {
                menubar: answer["menubar"].as_bool().unwrap_or(true),
                top_toolbar: answer["top_toolbar"].as_bool().unwrap_or(true),
                side_toolbars: answer["side_toolbars"].as_bool().unwrap_or(true),
                status_bar: answer["status_bar"].as_bool().unwrap_or(true),
            };
            plan::response(
                &probe,
                "kiapi.backplane.embed.SetChromeResponse",
                &encode_response(chrome),
            )
        }
        Err(why) => action::refusal(&probe, 3, &why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chrome_patch_preserves_unset_fields_and_round_trips() {
        let mut c = Chrome::default();
        assert_eq!(
            c,
            Chrome {
                menubar: true,
                top_toolbar: true,
                side_toolbars: true,
                status_bar: true,
            }
        );
        c.apply(ChromePatch {
            top_toolbar: Some(false),
            status_bar: Some(false),
            ..Default::default()
        });
        assert_eq!(
            c,
            Chrome {
                menubar: true,
                top_toolbar: false,
                side_toolbars: true,
                status_bar: false,
            }
        );
        c.apply(ChromePatch {
            menubar: Some(false),
            top_toolbar: Some(true),
            ..Default::default()
        });
        assert_eq!(
            c,
            Chrome {
                menubar: false,
                top_toolbar: true,
                side_toolbars: true,
                status_bar: false,
            }
        );
    }

    #[test]
    fn set_chrome_round_trips_through_editor_and_handles_refusals() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let head = [field(1, b"token"), field(2, &[8, 1])].concat();
        let probe = plan::response(&head, "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |data: &[u8]| field(2, &[field(1, SET.as_bytes()), field(2, data)].concat());

        // Denied by engine never reaches editor.
        let denied = field(2, &[8, 6]);
        let hide_top = ask(&[16, 0, 32, 0]);
        assert_eq!(set(&hide_top, denied.clone(), &client), denied);
        // Malformed protobuf fails locally.
        assert_eq!(part(&set(&ask(&[10, 200]), probe.clone(), &client), 2).unwrap()[..2], [8, 3]);

        let job = std::thread::spawn(move || {
            let ok = set(&hide_top, probe.clone(), &client);
            let any = part(&ok, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"/kiapi.backplane.embed.SetChromeResponse"));
            let body = part(any, 2).unwrap();
            assert_eq!(crate::engine::agents::number(body, 1), 1);
            assert_eq!(crate::engine::agents::number(body, 2), 0);
            assert_eq!(crate::engine::agents::number(body, 3), 1);
            assert_eq!(crate::engine::agents::number(body, 4), 0);
        });

        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let env = bridge.drain_requests().pop().unwrap();
        let IpcCommand::Raw { cmd, params } = &env.command else { panic!() };
        assert_eq!(cmd, "embed.set_chrome");
        assert_eq!(
            params,
            &json!({
                "menubar": Value::Null,
                "top_toolbar": false,
                "side_toolbars": Value::Null,
                "status_bar": false,
            })
        );
        env.reply_ok(json!({
            "menubar": true,
            "top_toolbar": false,
            "side_toolbars": true,
            "status_bar": false,
        }));
        job.join().unwrap();
    }
}
