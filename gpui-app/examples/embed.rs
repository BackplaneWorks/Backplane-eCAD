//! Run a real GPUI host with an embedded editor and no IPC socket.
//! cargo run --example embed -- FILE.kicad_pcb GND
//! Use a disposable board or schematic. The smoke test changes only the
//! camera and review state, then exits. Set KB_EMBED_HOLD_MS for screenshots.
//! With KB_EMBED_SOCKET=PATH the pane serves KiCad's API there instead, opens the file and stays until the program
//! is ended: gpui-app/scripts/embed-live.py drives it. The host then has a field of its own for the keyboard, and
//! takes lines on stdin: `focus` puts the keyboard there and `key ctrl-k` presses a key.
//! The comment key (;) prints what the host is handed, and so does a start without a graphics card.
use gpui::{
    App, Application, Bounds, Context, Entity, FocusHandle, Keystroke, Window, WindowBounds, WindowOptions, div,
    prelude::*, px, size,
};
use kicad_blood_gpui::{
    editors::pane::{KicadBloodPane, Options, comment::CommentKey, graphics::GraphicsNotice},
    ipc::{IpcClient, IpcCommand, IpcContext},
    ui::icons::Assets,
};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

struct Host(Entity<KicadBloodPane>, FocusHandle);

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .track_focus(&self.1)
                    .px_3()
                    .py_1()
                    .bg(gpui::rgb(0x203343))
                    .text_color(gpui::white())
                    .child("Embedded editor   /   In-process review"),
            )
            .child(div().flex_1().min_h_0().child(self.0.clone()))
    }
}

fn check(client: IpcClient, path: PathBuf, net: String) -> Result<(), String> {
    let timeout = Duration::from_secs(30);
    let ctx = IpcContext {
        actor: Some("agent:embed-test".into()),
        document: Some(path.to_str().ok_or("Expected a UTF-8 path")?.to_owned()),
        ..Default::default()
    };
    if client.call(IpcCommand::Ping, timeout)? != "pong" {
        return Err("Ping failed".into());
    }
    client.call(IpcCommand::Open { path }, timeout)?;
    let request = |name: &str, params: Value| {
        client.call_with(
            IpcCommand::Raw {
                cmd: name.into(),
                params,
            },
            ctx.clone(),
            timeout,
        )
    };
    let frame = |after: u64| {
        let start = Instant::now();
        loop {
            let stats = request("GetReviewFocus", json!({"frame_stats_only":true}))?;
            let id = stats["presented"].as_u64().ok_or("Missing frame counter")?;
            if stats["complete"] == true && id > after {
                eprintln!("{stats}");
                break Ok(id);
            }
            if start.elapsed() > timeout {
                break Err(format!("No complete frame after {after}: {stats}"));
            }
            thread::sleep(Duration::from_millis(25));
        }
    };
    let initial = request("GetReviewFocus", json!({}))?;
    if !initial["seq"].is_number() || !initial["spec"].is_null() {
        return Err("Expected a fresh document with no active review".into());
    }
    let before = frame(0)?;
    let focus = request("SetReviewFocus", json!({"spec":{"nets":[net]}}))?;
    frame(before)?;
    let state = request("GetReviewFocus", json!({}))?;
    if state["spec"]["nets"] != json!([net]) || focus["matched_nets"] != json!([net]) {
        return Err(format!("Unexpected review result: {focus}"));
    }
    eprintln!("Review presented: {net}");
    if let Some(ms) = std::env::var("KB_EMBED_HOLD_MS")
        .ok()
        .and_then(|v| v.parse().ok())
    {
        thread::sleep(Duration::from_millis(ms));
    }
    let reviewed = frame(0)?;
    request("ClearReviewFocus", json!({}))?;
    frame(reviewed)?;
    let cleared = request("GetReviewFocus", json!({}))?;
    if !cleared["spec"].is_null() || cleared["seq"] != initial["seq"] {
        return Err(format!("Unexpected state after clear: {cleared}"));
    }
    Ok(())
}

/// Does what stdin says, for a script that plays the person at the host.
fn listen(host: &Entity<Host>, window: &mut Window, cx: &mut App) {
    let field = host.read(cx).1.clone();
    field.focus(window);
    let (tx, rx) = async_channel::unbounded::<String>();
    thread::spawn(move || {
        for line in std::io::stdin().lines().map_while(Result::ok) {
            if tx.send_blocking(line).is_err() {
                break;
            }
        }
    });
    let hold = host.clone();
    window
        .spawn(cx, async move |cx| {
            while let Ok(line) = rx.recv().await {
                let field = field.clone();
                let done = cx.update(|window, cx| match line.split_once(' ') {
                    _ if line == "focus" => field.focus(window),
                    _ if line == "keyboard" => {
                        eprintln!("Keyboard: {}", if field.is_focused(window) { "host" } else { "editor" });
                    }
                    Some(("key", key)) => match Keystroke::parse(key) {
                        Ok(key) => _ = window.dispatch_keystroke(key, cx),
                        Err(e) => eprintln!("{e}"),
                    },
                    _ => eprintln!("Unknown line: {line}"),
                });
                if done.is_err() {
                    break;
                }
            }
            drop(hold);
        })
        .detach();
}

fn main() -> Result<(), String> {
    let mut args = std::env::args_os().skip(1);
    let path = PathBuf::from(args.next().ok_or("Expected a board or schematic")?)
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let net = args
        .next()
        .unwrap_or_else(|| "GND".into())
        .into_string()
        .map_err(|_| "Invalid net name")?;
    let socket = std::env::var_os("KB_EMBED_SOCKET").map(PathBuf::from);
    let served = socket.is_some();
    let (result, done) = mpsc::channel();
    Application::new()
        .with_assets(Assets)
        .run(move |cx: &mut App| {
            let bounds = Bounds::centered(None, size(px(1500.), px(950.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                ..Default::default()
            };
            cx.open_window(options, |window, cx| {
                let options = Options {
                    started: Instant::now(),
                    path: served.then(|| path.clone()),
                    socket: socket.clone(),
                    timings: false,
                };
                let pane = cx.new(|cx| KicadBloodPane::new(options, window, cx));
                cx.subscribe(&pane, |_, key: &CommentKey, _| {
                    eprintln!("Comment key: {}", json!(key));
                    // KB_COMMENT_PNG=file.png keeps the picture that came with it.
                    if let (Some(picture), Some(file)) = (&key.picture, std::env::var_os("KB_COMMENT_PNG")) {
                        let _ = std::fs::write(file, &picture.png);
                    }
                }).detach();
                cx.subscribe(&pane, |_, told: &GraphicsNotice, _| eprintln!("Notice: {}", json!(told))).detach();
                KicadBloodPane::tell_of_the_program(&pane, cx);
                let host = cx.new(|cx| Host(pane.clone(), cx.focus_handle()));
                if served {
                    listen(&host, window, cx);
                    return host;
                }
                let client = pane.read(cx).client();
                // Calls wait for the pane's UI thread. Run them on a separate
                // thread, leaving GPUI and its background workers free to draw.
                let (tx, rx) = async_channel::bounded(1);
                thread::spawn(move || {
                    let _ = tx.send_blocking(check(client, path, net));
                });
                cx.spawn(async move |cx| {
                    let checked = rx
                        .recv()
                        .await
                        .unwrap_or_else(|_| Err("Host worker stopped".into()));
                    let _ = result.send(checked);
                    let _ = cx.update(|cx| cx.quit());
                })
                .detach();
                host
            })
            .expect("open host window");
            cx.activate(true);
        });
    if served {
        return Ok(());
    }
    done.try_recv()
        .map_err(|_| "Host closed before review finished")?
}
