//! KiCad's `kiapi.backplane.embed.SetTheme`: live process-wide theme switching
//! without modifying the user's saved settings files.
use super::*;
use crate::theme::ThemePreset;
use std::time::Duration;

pub(super) const SET: &str = "kiapi.backplane.embed.SetTheme";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AppliedTheme {
    pub mode: u8,
    pub chrome_preset: ThemePreset,
    pub canvas_preset: ThemePreset,
    pub gtk_dark: bool,
    pub color_theme: String,
    pub icon_theme: &'static str,
    pub detail: &'static str,
}

fn parse(request: &[u8]) -> Option<(u64, String)> {
    let raw = part(part(request, 2)?, 2).unwrap_or_default();
    let (mut mode, mut color_theme) = (0u64, Some(String::new()));
    plan::fields(raw, |key, value, data| match key {
        8 => mode = value,
        18 => color_theme = String::from_utf8(data.to_vec()).ok(),
        _ => {}
    })?;
    Some((mode, color_theme?))
}

/// Resolve a `SetTheme` request against the user's saved preset (matching
/// KiCad 17.4 `API_HANDLER_EMBED::handleSetTheme`).
pub(crate) fn resolve_theme(
    mode: u64,
    requested_color_theme: &str,
    saved_preset: ThemePreset,
) -> Result<AppliedTheme, String> {
    if mode > 2 {
        return Err("unknown theme mode".into());
    }
    let mode = mode as u8;
    let trimmed = requested_color_theme.trim();
    let without_ext = if trimmed
        .get(trimmed.len().saturating_sub(5)..)
        .is_some_and(|s| s.eq_ignore_ascii_case(".json"))
    {
        &trimmed[..trimmed.len() - 5]
    } else {
        trimmed
    };
    let normalized = without_ext.strip_prefix('/').unwrap_or(without_ext);
    let detail = match mode {
        1 => "light",
        2 => "dark",
        _ => "kicad",
    };

    let chrome_preset = match mode {
        1 => ThemePreset::BackplaneLight,
        2 => ThemePreset::BackplaneDark,
        _ => saved_preset,
    };
    let gtk_dark = match mode {
        1 => false,
        2 => true,
        _ => !saved_preset.is_light(),
    };
    let icon_theme = if mode == 2 || (mode == 0 && gtk_dark) { "dark" } else { "light" };

    if normalized.is_empty() {
        let (canvas_preset, color_theme) = match mode {
            1 => (ThemePreset::KicadDefaultDark, "_builtin_default".to_owned()),
            2 => (ThemePreset::BackplaneDark, "_builtin_backplane_dark".to_owned()),
            _ => (saved_preset, "(the person's own)".to_owned()),
        };
        return Ok(AppliedTheme {
            mode,
            chrome_preset,
            canvas_preset,
            gtk_dark,
            color_theme,
            icon_theme,
            detail,
        });
    }

    let canvas_preset = match normalized.to_ascii_lowercase().as_str() {
        "_builtin_default" | "kicad default" | "_builtin_classic" | "kicad classic" | "kicad-dark" => {
            ThemePreset::KicadDefaultDark
        }
        "_builtin_backplane_dark"
        | "american-embedded-dark"
        | "american embedded dark"
        | "backplane-dark"
        | "dark" => ThemePreset::BackplaneDark,
        "american-embedded-light"
        | "american embedded light"
        | "backplane-light"
        | "light" => ThemePreset::BackplaneLight,
        _ => return Err(format!("unknown color_theme: {without_ext}")),
    };
    Ok(AppliedTheme {
        mode,
        chrome_preset,
        canvas_preset,
        gtk_dark,
        color_theme: normalized.to_owned(),
        icon_theme,
        detail,
    })
}

fn encode_response(mode: u64, gtk_dark: bool, color_theme: &str, icon_theme: &str) -> Vec<u8> {
    [
        events::count(1, mode),
        events::count(2, u64::from(gtk_dark)),
        events::text(3, color_theme),
        events::text(4, icon_theme),
    ]
    .concat()
}

pub(super) fn set(request: &[u8], probe: Vec<u8>, client: &IpcClient) -> Vec<u8> {
    if plan::documents(&probe).is_none() {
        return probe;
    }
    let Some((mode, color_theme)) = parse(request) else {
        return action::refusal(&probe, 3, "Malformed SetTheme");
    };
    let raw = IpcCommand::Raw {
        cmd: "embed.set_theme".into(),
        params: json!({ "mode": mode, "color_theme": color_theme }),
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
            let data = encode_response(
                answer["mode"].as_u64().unwrap_or(mode),
                answer["gtk_dark"].as_bool().unwrap_or(false),
                answer["color_theme"].as_str().unwrap_or_default(),
                answer["icon_theme"].as_str().unwrap_or("dark"),
            );
            plan::response(&probe, "kiapi.backplane.embed.SetThemeResponse", &data)
        }
        Err(why) => action::refusal(&probe, 3, &why),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_theme_matches_kicad_modes_and_refusals() {
        let light = resolve_theme(1, "", ThemePreset::BackplaneDark).unwrap();
        assert_eq!(light.chrome_preset, ThemePreset::BackplaneLight);
        assert_eq!(light.canvas_preset, ThemePreset::KicadDefaultDark);
        assert!(!light.gtk_dark);
        assert_eq!(light.color_theme, "_builtin_default");
        assert_eq!(light.icon_theme, "light");
        assert_eq!(light.detail, "light");
        // Replaying the returned color_theme for TM_LIGHT round-trips identically.
        assert_eq!(resolve_theme(1, &light.color_theme, ThemePreset::BackplaneDark).unwrap(), light);

        let dark = resolve_theme(2, "", ThemePreset::BackplaneLight).unwrap();
        assert_eq!(dark.chrome_preset, ThemePreset::BackplaneDark);
        assert_eq!(dark.canvas_preset, ThemePreset::BackplaneDark);
        assert!(dark.gtk_dark);
        assert_eq!(dark.color_theme, "_builtin_backplane_dark");
        assert_eq!(dark.icon_theme, "dark");
        assert_eq!(dark.detail, "dark");

        let own = resolve_theme(0, "", ThemePreset::BackplaneLight).unwrap();
        assert_eq!(own.chrome_preset, ThemePreset::BackplaneLight);
        assert_eq!(own.canvas_preset, ThemePreset::BackplaneLight);
        assert!(!own.gtk_dark);
        assert_eq!(own.color_theme, "(the person's own)");
        assert_eq!(own.icon_theme, "light");
        assert_eq!(own.detail, "kicad");

        let named = resolve_theme(2, " /american-embedded-light.JSON ", ThemePreset::BackplaneDark).unwrap();
        assert_eq!(named.chrome_preset, ThemePreset::BackplaneDark);
        assert_eq!(named.canvas_preset, ThemePreset::BackplaneLight);
        assert!(named.gtk_dark);
        assert_eq!(named.color_theme, "american-embedded-light");
        assert_eq!(named.icon_theme, "dark");

        // Opposite polarity: TM_LIGHT + dark canvas override -> light chrome/icons, dark canvas.
        let light_dark_canvas = resolve_theme(1, "  _builtin_backplane_dark.JSON  ", ThemePreset::BackplaneDark).unwrap();
        assert_eq!(light_dark_canvas.chrome_preset, ThemePreset::BackplaneLight);
        assert_eq!(light_dark_canvas.canvas_preset, ThemePreset::BackplaneDark);
        assert!(!light_dark_canvas.gtk_dark);
        assert_eq!(light_dark_canvas.color_theme, "_builtin_backplane_dark");
        assert_eq!(light_dark_canvas.icon_theme, "light");
        assert_eq!(light_dark_canvas.detail, "light");

        // Mixed-case .JsOn suffix with TM_DARK + _builtin_default -> dark chrome/icons, _builtin_default canvas.
        let dark_default = resolve_theme(2, " _builtin_default.JsOn ", ThemePreset::BackplaneLight).unwrap();
        assert_eq!(dark_default.chrome_preset, ThemePreset::BackplaneDark);
        assert_eq!(dark_default.canvas_preset, ThemePreset::KicadDefaultDark);
        assert!(dark_default.gtk_dark);
        assert_eq!(dark_default.color_theme, "_builtin_default");
        assert_eq!(dark_default.icon_theme, "dark");
        assert_eq!(dark_default.detail, "dark");

        // Explicit _builtin_default keeps the exact same canvas across TM_LIGHT and TM_DARK while chrome flips.
        let light_default = resolve_theme(1, "_builtin_default", ThemePreset::BackplaneDark).unwrap();
        let t_light = crate::theme::Theme::with_canvas(light_default.chrome_preset, light_default.canvas_preset);
        let t_dark = crate::theme::Theme::with_canvas(dark_default.chrome_preset, dark_default.canvas_preset);
        assert!(t_light.preset.is_light() && !t_dark.preset.is_light());
        assert_eq!(t_light.canvas_preset, t_dark.canvas_preset);
        assert_eq!(t_light.canvas_bg, t_dark.canvas_bg);
        assert_eq!(t_light.canvas_is_light(), t_dark.canvas_is_light());

        // TM_KICAD with a light saved preset and dark canvas override keeps light chrome/icon polarity.
        let own_light_dark_canvas =
            resolve_theme(0, "_builtin_backplane_dark", ThemePreset::BackplaneLight).unwrap();
        assert_eq!(own_light_dark_canvas.chrome_preset, ThemePreset::BackplaneLight);
        assert_eq!(own_light_dark_canvas.canvas_preset, ThemePreset::BackplaneDark);
        assert!(!own_light_dark_canvas.gtk_dark);
        assert_eq!(own_light_dark_canvas.icon_theme, "light");
        assert_eq!(own_light_dark_canvas.color_theme, "_builtin_backplane_dark");

        // Multi-byte UTF-8 unknown theme names must return Err without panicking on suffix check.
        assert_eq!(
            resolve_theme(2, "夜空", ThemePreset::BackplaneDark).unwrap_err(),
            "unknown color_theme: 夜空"
        );
        assert_eq!(
            resolve_theme(2, "Éclat", ThemePreset::BackplaneDark).unwrap_err(),
            "unknown color_theme: Éclat"
        );

        assert_eq!(resolve_theme(9, "", ThemePreset::BackplaneDark).unwrap_err(), "unknown theme mode");
        assert_eq!(
            resolve_theme(2, "no-such-theme.json", ThemePreset::BackplaneDark).unwrap_err(),
            "unknown color_theme: no-such-theme"
        );
    }

    #[test]
    fn set_theme_round_trips_through_editor_and_propagates_refusals() {
        let bridge = crate::ipc::IpcBridge::in_process();
        let client = bridge.in_process_client();
        let (tx, rx) = std::sync::mpsc::channel();
        bridge.set_waker(std::sync::Arc::new(move || tx.send(()).unwrap()));
        let head = [field(1, b"token"), field(2, &[8, 1])].concat();
        let probe = plan::response(&head, "kiapi.backplane.v2.ListDocumentsResponse", &field(1, b"{}"));
        let ask = |data: &[u8]| field(2, &[field(1, SET.as_bytes()), field(2, data)].concat());

        // Denied by engine never reaches editor.
        let denied = field(2, &[8, 6]);
        let req_dark = ask(&[8, 2]);
        assert_eq!(set(&req_dark, denied.clone(), &client), denied);
        // Malformed protobuf fails locally.
        assert_eq!(part(&set(&ask(&[18, 200]), probe.clone(), &client), 2).unwrap()[..2], [8, 3]);

        let req_named = ask(&[vec![8, 1], field(2, b"american-embedded-light.json")].concat());
        let job = std::thread::spawn(move || {
            let ok = set(&req_named, probe.clone(), &client);
            let any = part(&ok, 3).unwrap();
            assert!(part(any, 1).unwrap().ends_with(b"/kiapi.backplane.embed.SetThemeResponse"));
            let body = part(any, 2).unwrap();
            assert_eq!(part(body, 3).unwrap(), b"american-embedded-light");
            assert_eq!(part(body, 4).unwrap(), b"light");

            let bad = set(&req_dark, probe, &client);
            assert_eq!(part(&bad, 2).unwrap(), [vec![8, 3], field(2, b"unknown color_theme: x")].concat());
        });

        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let env = bridge.drain_requests().pop().unwrap();
        let IpcCommand::Raw { cmd, params } = &env.command else { panic!() };
        assert_eq!(cmd, "embed.set_theme");
        assert_eq!(params, &json!({ "mode": 1, "color_theme": "american-embedded-light.json" }));
        env.reply_ok(json!({
            "mode": 1,
            "gtk_dark": false,
            "color_theme": "american-embedded-light",
            "icon_theme": "light",
        }));

        rx.recv_timeout(Duration::from_secs(3)).unwrap();
        let env = bridge.drain_requests().pop().unwrap();
        env.reply_ok(json!({ "status": 3, "error": "unknown color_theme: x" }));
        job.join().unwrap();
    }
}
