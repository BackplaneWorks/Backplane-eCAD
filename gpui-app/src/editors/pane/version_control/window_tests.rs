//! The Version Control panel in a real window, against real repositories: branches, discarding, undoing, conflicts and
//! signing in. What the dialogs are answered with is set beforehand.
use super::super::*;
use super::{Question, Transfer};
use core::prelude::v1::test;
use gpui::{AppContext, Application, EventEmitter, FocusHandle, Focusable, PromptResponse, WindowOptions};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::rc::Rc;

/// A dialog that is answered as soon as it is there.
struct Told(FocusHandle);
impl EventEmitter<PromptResponse> for Told {}
impl Focusable for Told {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.0.clone()
    }
}
impl Render for Told {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// The files of a folder over HTTP, for who signs in as "tester" with "right word".
fn guarded(root: PathBuf) -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty());
            let first = lines.next().unwrap_or_default();
            let known = lines.fold(false, |k, l| k || l.to_ascii_lowercase().starts_with("authorization:") && l.ends_with("Basic dGVzdGVyOnJpZ2h0IHdvcmQ="));
            let path = first.split(' ').nth(1).unwrap_or_default().split('?').next().unwrap_or_default().trim_start_matches('/').to_owned();
            let (head, body) = if !known {
                ("401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"", vec![])
            } else {
                std::fs::read(root.join(path)).map_or(("404 Not Found", vec![]), |b| ("200 OK", b))
            };
            let _ = write!(stream, "HTTP/1.1 {head}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(&body);
        }
    });
    port
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn version_control_settles_conflicts_and_signs_in() {
    crate::window_test::on_main(version_control_settles_conflicts_and_signs_in_in_a_window)
}

fn version_control_settles_conflicts_and_signs_in_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let (dir, other, remote) = (root.join("work"), root.join("other"), root.join("remote.git"));
    std::fs::create_dir(&dir).unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    for f in ["carrier.kicad_pcb", "carrier.kicad_pro", "carrier.kicad_sch"] {
        std::fs::copy(from.join(f), dir.join(f)).unwrap();
    }
    let git = |at: &Path, args: &[&str]| {
        let who = ["-c", "user.name=Test Person", "-c", "user.email=test@example.invalid", "-c", "commit.gpgSign=false"];
        let out = std::process::Command::new("git").arg("-C").arg(at).args(who).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(&root, &["init", "-q", "--bare", "remote.git"]);
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let board = dir.join("carrier.kicad_pcb");
        let answers = Rc::new(RefCell::new((VecDeque::<usize>::new(), Vec::<String>::new())));
        let told = answers.clone();
        cx.set_prompt_builder(move |_, message, _, _, handle, window, cx| {
            let mut told = told.borrow_mut();
            told.1.push(message.to_owned());
            let answer = told.0.pop_front().unwrap_or_else(|| panic!("a dialog nobody awaits: {message}"));
            let view = cx.new(|cx| Told(cx.focus_handle()));
            let shown = handle.with_view(view.clone(), window, cx);
            view.update(cx, |_, cx| cx.emit(PromptResponse(answer)));
            shown
        });
        let made = Rc::new(RefCell::new(None));
        let (keep, path) = (made.clone(), board.clone());
        let window = cx.open_window(WindowOptions::default(), |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx));
            keep.replace(Some(pane.clone()));
            cx.new(|_| Shows(pane))
        }).unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&mut KicadBloodPane) -> bool| {
                for _ in 0..200 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if pane.update(cx, |p, _| ready(p)).unwrap() {
                        return;
                    }
                }
                let said = pane.update(cx, |p, _| (p.message.clone(), p.vc_seen())).unwrap();
                panic!("not in time: {what}, it says {said:?}, asked {:?}", answers.borrow().1);
            };
            let says = async |cx: &mut gpui::AsyncApp, text: &str| until(cx, text, &|p| p.vc_seen().2.is_some_and(|s| s.starts_with(text))).await;
            let press = |cx: &mut gpui::AsyncApp, what: &str| window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.vc_press_named(what, window, cx))).unwrap();
            let key = |cx: &mut gpui::AsyncApp, key: &str, typed: Option<&str>| window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.prompt_key(key, typed.map(str::to_owned), window, cx))).unwrap();
            let answer = |with: &[usize]| answers.borrow_mut().0.extend(with);
            let asked = async |cx: &mut gpui::AsyncApp, what: &str, right: &dyn Fn(&Question) -> bool| until(cx, what, &|p| matches!(p.prompt.as_ref().map(|p| &p.ask), Some(Ask::VersionControl(q)) if right(q))).await;
            let typed = |cx: &mut gpui::AsyncApp, text: &str| {
                key(cx, "x", Some(text));
                key(cx, "enter", None);
            };
            let track = |id: u32| format!("70000000-0000-4000-8000-{id:012}");
            // A track of its own in the open board, saved.
            let add_track = |cx: &mut gpui::AsyncApp, id: u32| {
                let made = crate::editors::sexpr::parse(&format!(r#"(segment (start {0} 40) (end {0} 50) (width 0.25) (layer "F.Cu") (net 1) (uuid "{1}"))"#, 58 + id * 2, track(id))).unwrap();
                pane.update(cx, |p, _| p.sheet().unwrap().doc.rewrite("Track", &[made]).unwrap()).unwrap();
                window.update(cx, |_, _, cx| pane.update(cx, |p, cx| p.save_all(cx))).unwrap().unwrap();
            };
            until(cx, "the board", &|p| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).await;
            add_track(cx, 1);
            git(&dir, &["init", "-q"]);
            for (k, v) in [("user.name", "Test Person"), ("user.email", "test@example.invalid"), ("commit.gpgSign", "false")] {
                git(&dir, &["config", k, v]);
            }
            std::fs::write(dir.join(".gitignore"), ".history/\n").unwrap();
            git(&dir, &["add", "carrier.kicad_pcb", "carrier.kicad_pro", "carrier.kicad_sch", ".gitignore"]);
            git(&dir, &["commit", "-q", "-m", "First"]);
            git(&dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
            let main = git(&dir, &["branch", "--show-current"]);
            git(&dir, &["push", "-q", "-u", "origin", &main]);
            git(&root, &["clone", "-q", "-b", &main, "remote.git", "other"]);
            pane.update(cx, |p, cx| p.toggle_version_control(cx)).unwrap().unwrap();
            until(cx, "the repository", &|p| p.vc_seen().0.as_deref() == Some("found")).await;

            // A new branch and back. With unsaved changes it stays where it is.
            press(cx, "branch");
            asked(cx, "which branch", &|q| matches!(q, Question::Branch { all } if all.len() == 1)).await;
            typed(cx, "try-out");
            says(cx, "Made branch try-out").await;
            assert_eq!(git(&dir, &["branch", "--show-current"]), "try-out");
            add_track(cx, 2);
            press(cx, "commit");
            asked(cx, "the message", &|q| matches!(q, Question::Message { count: 1, .. })).await;
            typed(cx, "On the branch");
            says(cx, "Committed locally.").await;
            press(cx, "branch");
            asked(cx, "which branch", &|q| matches!(q, Question::Branch { all } if all.len() == 2)).await;
            typed(cx, &main);
            says(cx, "Switched to").await;
            // The open board follows.
            until(cx, "the board of that branch", &|p| p.sheet().is_ok_and(|s| s.doc.text().is_ok_and(|t| t.contains(&track(1)) && !t.contains(&track(2))))).await;

            // Discarding: not when the dialog is turned down, and with a copy when it is not.
            add_track(cx, 3);
            until(cx, "the changed board", &|p| p.vc_seen().1 == ["carrier.kicad_pcb"]).await;
            press(cx, "choose carrier.kicad_pcb");
            answer(&[1]);
            press(cx, "discard");
            cx.background_executor().timer(Duration::from_millis(400)).await;
            assert!(std::fs::read_to_string(&board).unwrap().contains(&track(3)));
            answer(&[0]);
            press(cx, "discard");
            says(cx, "Discarded. A copy is at ").await;
            let copy = pane.update(cx, |p, _| p.vc_seen().2.unwrap()["Discarded. A copy is at ".len()..].to_owned()).unwrap();
            assert!(std::fs::read_to_string(copy).unwrap().contains(&track(3)));
            until(cx, "the board as it was", &|p| p.sheet().is_ok_and(|s| s.doc.text().is_ok_and(|t| !t.contains(&track(3))))).await;
            until(cx, "nothing changed", &|p| p.vc_seen().1.is_empty()).await;

            // A commit is undone and made again with another message, then amended.
            add_track(cx, 4);
            until(cx, "the changed board", &|p| p.vc_seen().1 == ["carrier.kicad_pcb"]).await;
            press(cx, "commit");
            asked(cx, "the message", &|q| matches!(q, Question::Message { .. })).await;
            typed(cx, "Second");
            says(cx, "Committed locally.").await;
            press(cx, "undo");
            says(cx, "Undid the last commit.").await;
            assert_eq!(git(&dir, &["log", "--format=%s"]), "First");
            until(cx, "the change again", &|p| p.vc_seen().1 == ["carrier.kicad_pcb"]).await;
            press(cx, "commit");
            asked(cx, "the message again", &|q| matches!(q, Question::Message { amend: false, .. })).await;
            assert_eq!(pane.update(cx, |p, _| p.prompt.as_ref().unwrap().value.clone()).unwrap(), "Second");
            key(cx, "enter", None);
            says(cx, "Committed locally.").await;
            assert_eq!(git(&dir, &["log", "--format=%s"]), "Second\nFirst");
            press(cx, "amend");
            asked(cx, "the last message", &|q| matches!(q, Question::Message { amend: true, count: 0, .. })).await;
            assert_eq!(pane.update(cx, |p, _| p.prompt.as_ref().unwrap().value.clone()).unwrap(), "Second");
            typed(cx, " once more");
            says(cx, "Committed locally.").await;
            let log = git(&dir, &["log", "--format=%s"]);
            assert!(log.ends_with(" once more\nFirst") && log.lines().count() == 2, "{log}");

            // The other side changes the same line as this one.
            let thickness = |at: &Path, to: &str| {
                let text = std::fs::read_to_string(at).unwrap();
                let from = text.find("(thickness ").unwrap();
                let end = from + text[from..].find(')').unwrap();
                std::fs::write(at, format!("{}(thickness {to}{}", &text[..from], &text[end..])).unwrap();
            };
            let theirs = |to: &str| {
                git(&other, &["pull", "-q", "--ff-only"]);
                thickness(&other.join("carrier.kicad_pcb"), to);
                git(&other, &["commit", "-q", "-am", &format!("Theirs {to}")]);
                git(&other, &["push", "-q"]);
            };
            let ours = |to: &str| {
                thickness(&board, to);
                git(&dir, &["commit", "-q", "-am", &format!("Ours {to}")]);
            };
            theirs("0.8");
            ours("1.2");
            until(cx, "the thinner board", &|p| p.sheet().is_ok_and(|s| s.doc.text().is_ok_and(|t| t.contains("(thickness 1.2)")))).await;
            press(cx, "push");
            says(cx, "Someone else pushed changes first.").await;
            // Cancel takes all of it back.
            let before = (std::fs::read(&board).unwrap(), git(&dir, &["rev-parse", "HEAD"]));
            answer(&[2]);
            press(cx, "get");
            says(cx, "Getting changes was cancelled.").await;
            assert_eq!((std::fs::read(&board).unwrap(), git(&dir, &["rev-parse", "HEAD"])), before);
            assert!(answers.borrow().1.last().unwrap().contains("'carrier.kicad_pcb' was changed both here and on the remote"));
            // Theirs.
            answer(&[0]);
            press(cx, "get");
            says(cx, "Changes merged.").await;
            assert_eq!(std::fs::read(&board).unwrap(), std::fs::read(other.join("carrier.kicad_pcb")).unwrap());
            assert_eq!(git(&dir, &["log", "-1", "--format=%P"]).split(' ').count(), 2);
            until(cx, "their board", &|p| p.sheet().is_ok_and(|s| s.doc.text().is_ok_and(|t| t.contains("(thickness 0.8)")))).await;
            press(cx, "push");
            says(cx, "Pushed to remote.").await;
            // Ours.
            theirs("0.6");
            ours("2");
            answer(&[1]);
            press(cx, "get");
            says(cx, "Changes merged.").await;
            assert!(std::fs::read_to_string(&board).unwrap().contains("(thickness 2)"));
            press(cx, "push");
            says(cx, "Pushed to remote.").await;
            assert_eq!(git(&remote, &["rev-parse", &main]), git(&dir, &["rev-parse", "HEAD"]));

            // A merge that was begun in a terminal: decided here, or given up.
            theirs("0.4");
            ours("3");
            git(&dir, &["fetch", "-q"]);
            let begin = || assert!(!std::process::Command::new("git").arg("-C").arg(&dir).args(["merge", "-q", "@{u}"]).output().unwrap().status.success());
            begin();
            until(cx, "the merge", &|p| p.vc_status().is_some_and(|s| s.1.under.is_some())).await;
            answer(&[0]);
            press(cx, "abandon");
            says(cx, "Back at the last commit.").await;
            assert!(std::fs::read_to_string(&board).unwrap().contains("(thickness 3)") && !dir.join(".git/MERGE_HEAD").exists());
            begin();
            until(cx, "the merge", &|p| p.vc_status().is_some_and(|s| s.1.under.is_some())).await;
            answer(&[1]);
            press(cx, "resolve");
            says(cx, "Changes merged.").await;
            assert!(std::fs::read_to_string(&board).unwrap().contains("(thickness 3)") && !dir.join(".git/MERGE_HEAD").exists());
            press(cx, "push");
            says(cx, "Pushed to remote.").await;

            // A remote that wants to know who it is.
            theirs("0.5");
            git(&remote, &["update-server-info"]);
            let port = guarded(root.clone());
            git(&dir, &["remote", "set-url", "origin", &format!("http://127.0.0.1:{port}/remote.git")]);
            press(cx, "get");
            asked(cx, "who it is", &|q| *q == Question::SignName { then: Transfer::Get }).await;
            says(cx, "The remote wants you to sign in").await;
            for (word, end) in [("wrong word", "The remote did not take that name and password"), ("right word", "Changes received.")] {
                typed(cx, "tester");
                asked(cx, "the password", &|q| q.is_secret()).await;
                typed(cx, word);
                says(cx, end).await;
            }
            until(cx, "what was behind it", &|p| p.sheet().is_ok_and(|s| s.doc.text().is_ok_and(|t| t.contains("(thickness 0.5)")))).await;
            let config = std::fs::read_to_string(dir.join(".git/config")).unwrap();
            assert!(!config.contains("right word") && !config.contains("tester"), "{config}");

            // What a commit was, with how the open board differs from it.
            let first = git(&dir, &["rev-list", "--max-parents=0", "HEAD"]);
            press(cx, &format!("logged {first}"));
            until(cx, "the commit", &|p| p.resolution.is_some()).await;
            let pages = pane.update(cx, |p, _| p.resolution.take().unwrap().page_texts()).unwrap();
            assert!(pages[0].1.contains("Test Person") && pages[1].0 == "Open Drawing Since Then" && pages[1].1.contains("Section 'general' differs."), "{pages:?}");
            assert!(answers.borrow().0.is_empty(), "every dialog came");
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        })
        .detach();
    });
    assert!(done.get());
}
