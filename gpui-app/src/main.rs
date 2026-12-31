use gpui::{App, Application, Bounds, PromptLevel, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size};
use kicad_blood_gpui::editors::pane::{KicadBloodPane, Options, Preload};
use std::{path::PathBuf, time::Instant};

const USAGE: &str = "kicad-blood [--ipc SOCKET] [--timings] [--exit-after SECONDS] [FILE.kicad_pro|.kicad_sch|.kicad_pcb|.kicad_mbsch|.kicad_mbasm|.gbr|.gbrjob|.drl]";

fn main() {
    let started = Instant::now();
    // SAFETY: nothing has started a thread yet.
    #[cfg(target_os = "linux")]
    unsafe {
        kicad_blood_gpui::gpus::narrow()
    };
    env_logger::init();
    let mut options = Options { started, path: None, socket: None, timings: false };
    let mut exit_after = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--ipc") => options.socket = args.next().map(PathBuf::from),
            Some("--timings") => options.timings = true,
            Some("--exit-after") => exit_after = args.next().and_then(|s| s.to_str()?.parse::<f64>().ok()),
            Some("-h" | "--help") => return println!("{USAGE}"),
            Some(flag) if flag.starts_with('-') => {
                eprintln!("Unknown option {flag}\n{USAGE}");
                std::process::exit(2);
            }
            _ => options.path = Some(std::path::absolute(&arg).unwrap_or(arg.into())),
        }
    }
    let early = options.path.clone().map(|p| Preload::start(p, None));
    Application::new()
        .with_assets(kicad_blood_gpui::ui::icons::Assets)
        .run(move |cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(1500.), px(950.)), cx);
        let window = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions { title: Some("Backplane-eCAD".into()), ..Default::default() }),
            ..Default::default()
        };
        let opened = cx.open_window(window, |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::preloaded(options, early, window, cx));
            pane.read(cx).ask_for_notes();
            pane.update(cx, |p, _| p.enable_standalone_exit());
            KicadBloodPane::tell_of_the_program(&pane, cx);
            let editor = pane.downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                editor.upgrade().is_none_or(|pane| may_close(&pane, window, cx))
            });
            let mut shown = String::new();
            window
                .observe(&pane, cx, move |pane, window, cx| {
                    let title = pane.read(cx).window_title();
                    if title != shown {
                        window.set_window_title(&title);
                        shown = title;
                    }
                })
                .detach();
            pane
        });
        match opened {
            // The other windows show panes of this one, and it asked about their changes too.
            Ok(main) => cx
                .on_window_closed(move |cx| {
                    if !cx.windows().contains(&main.into()) {
                        cx.quit();
                    }
                })
                .detach(),
            Err(e) => {
                eprintln!("Could not open a window: {e:#}");
                // Nothing is open that could be lost, and a script must not take this for a run that went well.
                std::process::exit(1);
            }
        }
        cx.activate(true);
        if let Some(seconds) = exit_after {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_secs_f64(seconds)).await;
                let _ = cx.update(|cx| cx.quit());
            })
            .detach();
        }
    });
}

/// Whether the window may close at once. If not the person is asked, and it closes with their answer.
fn may_close(pane: &gpui::Entity<KicadBloodPane>, window: &mut gpui::Window, cx: &mut gpui::App) -> bool {
    let unsaved = pane.update(cx, |p, cx| p.unsaved_at_close(cx));
    if unsaved.is_empty() {
        return true;
    }
    let names: Vec<_> = unsaved.iter().map(|p| p.display().to_string()).collect();
    let answer = window.prompt(
        PromptLevel::Warning,
        "Save changes before closing?",
        Some(&names.join("\n")),
        &["Save", "Discard", "Cancel"],
        cx,
    );
    let pane = pane.clone();
    window
        .spawn(cx, async move |cx| {
            let choice = answer.await.unwrap_or(2);
            let _ = cx.update(|window, cx| {
                if choice > 1 {
                    return;
                }
                // After Discard something may have changed that they were not told of: they are asked again.
                if pane.update(cx, |p, cx| p.may_close(&unsaved, choice == 0, cx)) || choice == 1 && may_close(&pane, window, cx) {
                    cx.quit();
                }
            });
        })
        .detach();
    false
}
