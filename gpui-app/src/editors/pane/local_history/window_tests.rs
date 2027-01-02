//! The history, plan and help commands in a real window, asked for as programs ask: by `RunAction`.
use super::super::*;
use super::{repo, settings};
use core::prelude::v1::test;
use gpui::{AppContext, Application, WindowOptions};
use std::{cell::Cell, rc::Rc};

const PLAN: &str = r#"{"format":1,"board":"carrier.kicad_pcb","revision":1,"groups":[{"id":"g","name":"G","nets":["+3V3"]}],
    "corridors":[{"id":"c-1","group":"g","layer":"F.Cu","path":[[0,0],[9,0]],"width":1,"status":"proposed"}]}"#;

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn history_and_plan_commands_do_what_they_say() {
    crate::window_test::on_main(history_and_plan_commands_do_what_they_say_in_a_window)
}

fn history_and_plan_commands_do_what_they_say_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    for f in ["carrier.kicad_pcb", "carrier.kicad_pro", "carrier.kicad_sch"] {
        std::fs::copy(from.join(f), dir.join(f)).unwrap();
    }
    std::fs::write(dir.join("carrier.kicad_plan"), PLAN).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let board = dir.join("carrier.kicad_pcb");
        let made = Rc::new(std::cell::RefCell::new(None));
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
                let said = pane.update(cx, |p, _| p.message.clone()).unwrap();
                panic!("not in time: {what}, it says {said:?}");
            };
            let client = pane.update(cx, |p, _| p.client()).unwrap();
            let run = async |cx: &mut gpui::AsyncApp, action: &str| {
                pane.update(cx, |p, _| p.message = None).unwrap();
                let (client, action) = (client.clone(), action.to_owned());
                let asked = cx.background_executor().spawn(async move {
                    client.call(IpcCommand::Raw { cmd: "action.run".into(), params: json!({ "action": action, "frame": 3 }) }, Duration::from_secs(9))
                });
                asked.await.unwrap()["status"].as_u64().unwrap()
            };
            let enter = |cx: &mut gpui::AsyncApp| window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.answer(window, cx))).unwrap();
            until(cx, "the board", &|p| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).await;

            // No version yet.
            assert_eq!(run(cx, "pcbnew.InspectionTool.CompareBoardWithHistory").await, 0);
            until(cx, "nothing to compare with", &|p| p.message.as_deref() == Some("No local history snapshots for this project.")).await;
            assert_eq!(run(cx, "pcbnew.EditorControl.rescueAutosave").await, 0);
            until(cx, "nothing to rescue", &|p| p.message.as_deref().is_some_and(|m| m.contains("has no autosave"))).await;

            // A save, then a change that is kept by itself.
            let track = |id: u32, x: u32| crate::editors::sexpr::parse(&format!(r#"(segment (start {x} 40) (end {x} 50) (width 0.25) (layer "F.Cu") (net 1) (uuid "70000000-0000-4000-8000-{id:012}"))"#)).unwrap();
            pane.update(cx, |p, _| p.sheet().unwrap().doc.rewrite("Track", &[track(1, 60)]).unwrap()).unwrap();
            assert_eq!(run(cx, "common.Control.save").await, 0);
            let project = repo::Project::of(&board).unwrap();
            let history = repo::History::new(dir.join(".history"), project);
            for _ in 0..100 {
                if history.last_save("pcb").is_some() { break }
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
            let titles = || history.snapshots().unwrap().iter().map(|s| s.title.clone()).collect::<Vec<_>>();
            assert_eq!(titles(), ["PCB Save"]);
            let saved = std::fs::read(&board).unwrap();
            assert_eq!(history.file(history.last_save("pcb").unwrap(), "carrier.kicad_pcb").unwrap().unwrap(), saved);
            pane.update(cx, |p, cx| {
                let start = Instant::now();
                p.keep_changes(start, cx);
                p.sheet().unwrap().doc.rewrite("Track", &[track(2, 65)]).unwrap();
                p.keep_changes(start, cx);
                p.keep_changes(start + Duration::from_secs(9), cx);
            }).unwrap();
            for _ in 0..100 {
                if titles().len() == 2 { break }
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
            assert_eq!(titles(), ["Autosave", "PCB Save"]);
            assert_eq!(std::fs::read(&board).unwrap(), saved, "the file is as it was saved");

            // It offers the first version that differs, which is the save.
            assert_eq!(run(cx, "pcbnew.InspectionTool.CompareBoardWithHistory").await, 0);
            until(cx, "the versions", &|p| p.prompt.is_some()).await;
            pane.update(cx, |p, _| {
                let prompt = p.prompt.as_ref().unwrap();
                assert_eq!(prompt.choices.len(), 2);
                assert!(prompt.value.starts_with("PCB Save, just now ("), "{}", prompt.value);
            }).unwrap();
            enter(cx);
            until(cx, "the differences", &|p| p.resolution.is_some()).await;
            pane.update(cx, |p, _| {
                let text = p.resolution.take().unwrap().text().unwrap();
                assert!(text.contains("Added in Open Document (1)"), "{text}");
            }).unwrap();

            // What was never saved comes back after the change is given up.
            window.update(cx, |_, _, cx| pane.update(cx, |p, cx| p.read_back(board.clone(), cx))).unwrap();
            until(cx, "the file again", &|p| !p.sheet().unwrap().doc.unsaved_now() && !p.sheet().unwrap().doc.text().unwrap().contains("70000000-0000-4000-8000-000000000002")).await;
            assert_eq!(run(cx, "pcbnew.EditorControl.rescueAutosave").await, 0);
            until(cx, "the question", &|p| p.rescue_asked()).await;
            pane.update(cx, |p, cx| p.rescue_answer(true, cx)).unwrap();
            until(cx, "the autosave", &|p| p.sheet().unwrap().doc.text().unwrap().contains("70000000-0000-4000-8000-000000000002")).await;
            assert!(std::fs::read_to_string(&board).unwrap().contains("70000000-0000-4000-8000-000000000002"));
            assert!(history.snapshots().unwrap().iter().any(|s| history.file(s.id, "carrier.kicad_pcb").unwrap().as_ref() == Some(&saved)), "the save is still there");

            // The plan: programs are refused, the palette is not.
            assert_eq!(run(cx, "pcbnew.Plan.accept").await, 3);
            let palette = |cx: &mut gpui::AsyncApp, id: &str| {
                window.update(cx, |_, window, cx| pane.update(cx, |p, cx| { p.message = None; p.act(UiAction::ExecuteCommand(id.into()), window, cx) })).unwrap();
            };
            let plan = || crate::plan::Plan::parse(&std::fs::read_to_string(dir.join("carrier.kicad_plan")).unwrap()).unwrap().corridors[0].clone();
            palette(cx, "plan.accept");
            until(cx, "nothing is picked", &|p| p.message.as_deref() == Some("Pick a corridor or plane first")).await;
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.act(UiAction::PickPlanItem { id: "c-1".into(), add: false }, window, cx))).unwrap();
            palette(cx, "plan.accept");
            assert_eq!(plan().status, crate::plan::Status::Approved);
            palette(cx, "plan.reject");
            assert_eq!(plan().status, crate::plan::Status::Rejected);
            assert_eq!(run(cx, "pcbnew.Plan.moveToLayer").await, 0);
            pane.update(cx, |p, _| {
                let prompt = p.prompt.as_mut().unwrap();
                assert_eq!(prompt.choices, ["B.Cu"]);
                prompt.value = "B.Cu".into();
            }).unwrap();
            enter(cx);
            assert_eq!(plan().layer, "B.Cu");
            palette(cx, "plan.reject_layer");
            until(cx, "the layer is rejected", &|p| p.message.as_deref().is_some_and(|m| m.contains("on"))).await;
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}

/// The session before this one ended with unsaved changes of the board.
#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn unsaved_changes_of_an_earlier_session_are_asked_about_before_anything_changes() {
    crate::window_test::on_main(unsaved_changes_of_an_earlier_session_in_a_window)
}

fn unsaved_changes_of_an_earlier_session_in_a_window() {
    use crate::engine::agents::{Answer, answer, field, part};
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    for f in ["carrier.kicad_pcb", "carrier.kicad_pro", "carrier.kicad_sch"] {
        std::fs::copy(from.join(f), dir.join(f)).unwrap();
        let before = std::time::SystemTime::now() - Duration::from_secs(600);
        std::fs::File::options().write(true).open(dir.join(f)).unwrap().set_modified(before).unwrap();
    }
    let board = dir.join("carrier.kicad_pcb");
    let saved = std::fs::read_to_string(&board).unwrap();
    const LOST: &str = "70000000-0000-4000-8000-00000000000a";
    let end = saved.trim_end().len() - 1;
    let lost = format!("{}(segment (start 60 40) (end 60 50) (width 0.25) (layer \"F.Cu\") (net 1) (uuid \"{LOST}\"))\n)\n", &saved[..end]);
    super::keep_unsaved(&board, lost, &settings()).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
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
                let said = pane.update(cx, |p, _| p.message.clone()).unwrap();
                panic!("not in time: {what}, it says {said:?}");
            };
            // As an agent asks. The status, and why not.
            let agent = async |cx: &mut gpui::AsyncApp, what: &str| {
                let any = [field(1, format!("type.googleapis.com/kiapi.common.commands.{what}").as_bytes()), field(2, &field(1, &[8, 3]))].concat();
                let request = [field(1, &field(2, b"agent:a")), field(2, &any)].concat();
                let asked = cx.background_executor().spawn(async move { answer(&request, Duration::ZERO) });
                let Answer::Reply(reply) = asked.await.unwrap() else { panic!("{what} waits") };
                let status = part(&reply, 2).unwrap().to_vec();
                (crate::engine::agents::number(&status, 1), String::from_utf8_lossy(part(&status, 2).unwrap_or_default()).into_owned())
            };
            let has = |p: &mut KicadBloodPane| p.sheet().is_ok_and(|s| s.doc.text().unwrap().contains(LOST));
            until(cx, "the board", &|p| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).await;
            assert!(pane.update(cx, |p, _| p.rescue_asked() && !has(p)).unwrap(), "it is asked with the saved file behind it");

            // Nobody changes or saves anything before the answer, and agents are told why.
            for what in ["BeginCommit", "SaveDocument", "CreateItems"] {
                let (status, why) = agent(cx, what).await;
                assert!(status == 7 && why.contains("carrier.kicad_pcb has unsaved changes from an earlier session"), "{what}: {status} {why}");
            }
            assert_eq!(agent(cx, "SaveDocumentToString").await.0, 1, "they can look");
            let track = crate::editors::sexpr::parse(r#"(segment (start 70 40) (end 70 50) (width 0.25) (layer "F.Cu") (net 1) (uuid "70000000-0000-4000-8000-00000000000b"))"#).unwrap();
            pane.update(cx, |p, _| p.sheet().unwrap().doc.rewrite("Track", &[track.clone()]).unwrap()).unwrap();
            assert!(pane.update(cx, |p, _| p.sheet().unwrap().doc.save()).unwrap().unwrap_err().contains("has unsaved changes from an earlier session"));
            assert_eq!(std::fs::read_to_string(&board).unwrap(), saved);
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.run(Command::Undo, window, cx))).unwrap();
            assert!(pane.update(cx, |p, _| p.sheet().unwrap().doc.unsaved_now()).unwrap(), "no command either");
            pane.update(cx, |p, _| p.sheet().unwrap().doc.undo().unwrap()).unwrap();

            // The saved file, and still a way back.
            pane.update(cx, |p, cx| {
                p.rescue_key("enter", cx);
                assert!(p.rescue_asked(), "no answer is chosen yet");
                p.rescue_key("tab", cx);
                p.rescue_key("tab", cx);
                p.rescue_key("enter", cx);
                assert!(!p.rescue_asked() && p.message.is_none(), "{:?}", p.message);
                assert!(p.rescue_bar(cx).is_some());
            }).unwrap();
            assert_eq!(std::fs::read_to_string(&board).unwrap(), saved);
            // Also after they saved something else.
            let after = pane.update(cx, |p, cx| {
                p.sheet().unwrap().doc.rewrite("Track", &[track]).unwrap();
                p.sheet().unwrap().doc.save().unwrap();
                p.keep_saves(vec![board.clone()], true);
                std::fs::read_to_string(&board).unwrap()
            }).unwrap();
            assert!(after.contains("70000000-0000-4000-8000-00000000000b") && !after.contains(LOST));
            until(cx, "the save in the history", &|p| p.stands().is_some_and(|s| s.rescue.over)).await;
            assert!(pane.update(cx, |p, cx| p.rescue_bar(cx).is_some()).unwrap());
            assert_eq!(agent(cx, "BeginCommit").await.0, 1);

            // They change their mind.
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.act(UiAction::ExecuteCommand("file.rescue_autosave".into()), window, cx))).unwrap();
            until(cx, "the question again", &|p| p.rescue_asked()).await;
            pane.update(cx, |p, cx| p.rescue_answer(true, cx)).unwrap();
            until(cx, "the unsaved changes", &has).await;
            assert!(std::fs::read_to_string(&board).unwrap().contains(LOST));
            pane.update(cx, |p, cx| p.keep_changes(Instant::now(), cx)).unwrap();
            assert!(crate::engine::agents::held().is_none(), "agents go on");
            let backup = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with("_restore_backup_")).unwrap();
            assert_eq!(std::fs::read_to_string(backup.join("carrier.kicad_pcb")).unwrap(), after);
            assert!(backup.join("carrier.kicad_sch").is_file() && backup.join("carrier.kicad_pro").is_file());
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn unsaved_changes_of_a_schematic_are_restored() {
    crate::window_test::on_main(unsaved_changes_of_a_schematic_are_restored_in_a_window)
}

fn unsaved_changes_of_a_schematic_are_restored_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    for f in ["carrier.kicad_pcb", "carrier.kicad_pro", "carrier.kicad_sch"] {
        std::fs::copy(from.join(f), dir.join(f)).unwrap();
        let before = std::time::SystemTime::now() - Duration::from_secs(600);
        std::fs::File::options().write(true).open(dir.join(f)).unwrap().set_modified(before).unwrap();
    }
    let sheet = dir.join("carrier.kicad_sch");
    let saved = std::fs::read_to_string(&sheet).unwrap();
    const LOST: &str = "70000000-0000-4000-8000-00000000000c";
    let end = saved.trim_end().len() - 1;
    let lost = format!("{}(junction (at 50.8 50.8) (diameter 0) (color 0 0 0 0) (uuid \"{LOST}\"))\n)\n", &saved[..end]);
    super::keep_unsaved(&sheet, lost.clone(), &settings()).unwrap();
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), sheet.clone());
        cx.open_window(WindowOptions::default(), |window, cx| {
            let pane = cx.new(|cx| KicadBloodPane::new(Options { started: Instant::now(), path: Some(path), socket: None, timings: false }, window, cx));
            keep.replace(Some(pane.clone()));
            cx.new(|_| Shows(pane))
        }).unwrap();
        let pane = made.take().unwrap();
        cx.spawn(async move |cx| {
            let has = |p: &mut KicadBloodPane| p.sheet().is_ok_and(|s| s.doc.text().unwrap().contains(LOST));
            let until = async |cx: &mut gpui::AsyncApp, what: &str, ready: &dyn Fn(&mut KicadBloodPane) -> bool| {
                for _ in 0..200 {
                    cx.background_executor().timer(Duration::from_millis(50)).await;
                    if pane.update(cx, |p, _| ready(p)).unwrap() {
                        return;
                    }
                }
                panic!("not in time: {what}");
            };
            until(cx, "the schematic", &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.loading.is_none()).await;
            assert!(pane.update(cx, |p, _| p.rescue_asked() && !has(p)).unwrap());
            pane.update(cx, |p, cx| p.rescue_answer(true, cx)).unwrap();
            until(cx, "the unsaved changes", &has).await;
            assert_eq!(std::fs::read_to_string(&sheet).unwrap(), lost);
            let backup = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).find(|p| p.file_name().unwrap().to_string_lossy().starts_with("_restore_backup_")).unwrap();
            assert_eq!(std::fs::read_to_string(backup.join("carrier.kicad_sch")).unwrap(), saved);
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn version_control_commits_and_pushes_from_its_panel() {
    crate::window_test::on_main(version_control_commits_and_pushes_from_its_panel_in_a_window)
}

fn version_control_commits_and_pushes_from_its_panel_in_a_window() {
    use super::super::version_control::{Question, Transfer};
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap().join("work");
    let remote = tmp.path().canonicalize().unwrap().join("remote.git");
    std::fs::create_dir(&dir).unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    for f in ["carrier.kicad_pcb", "carrier.kicad_pro", "carrier.kicad_sch"] {
        std::fs::copy(from.join(f), dir.join(f)).unwrap();
    }
    let git = |at: &Path, args: &[&str]| {
        let out = std::process::Command::new("git").arg("-C").arg(at).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    };
    git(tmp.path(), &["init", "-q", "--bare", "remote.git"]);
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let board = dir.join("carrier.kicad_pcb");
        let made = Rc::new(std::cell::RefCell::new(None));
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
                panic!("not in time: {what}, it says {said:?}");
            };
            let press = |cx: &mut gpui::AsyncApp, what: &str| window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.vc_press_named(what, window, cx))).unwrap();
            let key = |cx: &mut gpui::AsyncApp, key: &str, typed: Option<&str>| window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.prompt_key(key, typed.map(str::to_owned), window, cx))).unwrap();
            until(cx, "the board", &|p| p.sheets.contains_key(&EditorMode::Pcb) && p.loading.is_none()).await;
            let client = pane.update(cx, |p, _| p.client()).unwrap();
            let asked = cx.background_executor().spawn(async move {
                client.call(IpcCommand::Raw { cmd: "action.run".into(), params: json!({ "action": "common.Control.showGitCommitPane", "frame": 3 }) }, Duration::from_secs(9))
            });
            assert_eq!(asked.await.unwrap()["status"].as_u64(), Some(0));
            until(cx, "no repository", &|p| p.vc_seen().0.as_deref() == Some("none")).await;

            // The sample has no item IDs until it is saved.
            let add_track = |cx: &mut gpui::AsyncApp, id: u32| {
                let track = crate::editors::sexpr::parse(&format!(r#"(segment (start {0} 40) (end {0} 50) (width 0.25) (layer "F.Cu") (net 1) (uuid "70000000-0000-4000-8000-{id:012}"))"#, 58 + id * 2)).unwrap();
                pane.update(cx, |p, _| p.sheet().unwrap().doc.rewrite("Track", &[track]).unwrap()).unwrap();
                window.update(cx, |_, _, cx| pane.update(cx, |p, cx| p.save_all(cx))).unwrap().unwrap();
            };
            add_track(cx, 1);

            // The first commit, with a name that is asked for.
            press(cx, "make");
            until(cx, "the files", &|p| p.vc_seen().1.len() >= 3).await;
            for (k, v) in [("user.name", ""), ("user.email", ""), ("user.useConfigOnly", "true"), ("commit.gpgSign", "false")] {
                git(&dir, &["config", k, v]);
            }
            press(cx, "commit");
            until(cx, "whose commit", &|p| matches!(p.prompt.as_ref().map(|p| &p.ask), Some(Ask::VersionControl(Question::AuthorName)))).await;
            for (typed, next) in [("Test Person", true), ("test@example.invalid", false)] {
                key(cx, "x", Some(typed));
                key(cx, "enter", None);
                assert_eq!(pane.update(cx, |p, _| p.prompt.is_some()).unwrap(), next);
            }
            until(cx, "the name is set", &|p| p.vc_seen().2.is_some_and(|s| s.starts_with("Your name"))).await;
            press(cx, "commit");
            until(cx, "the message", &|p| p.prompt.as_ref().is_some_and(|p| p.is_long())).await;
            key(cx, "x", Some("First version\n\nOf the carrier"));
            key(cx, "enter", None);
            until(cx, "the commit", &|p| p.vc_seen().2.as_deref() == Some("Committed locally.")).await;
            assert_eq!(git(&dir, &["log", "--format=%an %B"]), "Test Person First version\n\nOf the carrier");
            let listed = git(&dir, &["ls-files"]);
            assert!(listed.contains("carrier.kicad_pcb") && !listed.contains(".history"), "{listed}");

            // A saved change shows as one, with what is different in it.
            add_track(cx, 2);
            until(cx, "the changed board", &|p| p.vc_seen().1 == ["carrier.kicad_pcb"]).await;
            press(cx, "show carrier.kicad_pcb");
            until(cx, "the differences", &|p| p.resolution.is_some()).await;
            pane.update(cx, |p, _| {
                let text = p.resolution.take().unwrap().text().unwrap();
                assert!(text.contains("Added in Open Document (1)") && !text.contains("Removed from"), "{text}");
            }).unwrap();

            // Commit and push. A message that starts like an older one stays as it was typed.
            git(&dir, &["remote", "add", "origin", remote.to_str().unwrap()]);
            press(cx, "commit and push");
            until(cx, "the second message", &|p| p.prompt.is_some()).await;
            key(cx, "x", Some("First"));
            key(cx, "enter", None);
            until(cx, "the push", &|p| p.vc_seen().2.as_deref() == Some("Pushed to remote.")).await;
            let branch = git(&dir, &["branch", "--show-current"]);
            assert_eq!(git(&remote, &["log", "--format=%s", &branch]), "First\nFirst version");
            until(cx, "nothing left", &|p| p.vc_seen().1.is_empty()).await;

            // A word for the remote is never drawn.
            pane.update(cx, |p, _| {
                p.ask(Ask::VersionControl(Question::SignWord { name: "me".into(), then: Transfer::Push }), " s ");
                assert!(p.prompt.take().unwrap().is_secret());
            }).unwrap();
            press(cx, "history");
            cx.background_executor().timer(Duration::from_secs(2)).await;
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        })
        .detach();
    });
    assert!(done.get());
}

#[test]
#[ignore = "requires isolated X display and Blood runtime"]
fn a_schematic_is_compared_with_its_history() {
    crate::window_test::on_main(a_schematic_is_compared_with_its_history_in_a_window)
}

fn a_schematic_is_compared_with_its_history_in_a_window() {
    struct Shows(Entity<KicadBloodPane>);
    impl Render for Shows {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().canonicalize().unwrap();
    let from = Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/multiboard_sample/carrier");
    for f in ["carrier.kicad_pcb", "carrier.kicad_pro", "carrier.kicad_sch"] {
        std::fs::copy(from.join(f), dir.join(f)).unwrap();
    }
    let done = Rc::new(Cell::new(false));
    let ended = done.clone();
    Application::new().with_assets(crate::ui::icons::Assets).run(move |cx| {
        let file = dir.join("carrier.kicad_sch");
        let made = Rc::new(std::cell::RefCell::new(None));
        let (keep, path) = (made.clone(), file.clone());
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
                let said = pane.update(cx, |p, _| p.message.clone()).unwrap();
                panic!("not in time: {what}, it says {said:?}");
            };
            until(cx, "the schematic", &|p| p.sheets.contains_key(&EditorMode::Schematic) && p.loading.is_none()).await;
            let label = |cx: &mut gpui::AsyncApp, id: u32, name: &str| {
                let made = crate::editors::sexpr::parse(&format!(r#"(label "{name}" (at 50.8 {} 0) (effects (font (size 1.27 1.27)) (justify left bottom)) (uuid "80000000-0000-4000-8000-{id:012}"))"#, 40.64 + 2.54 * id as f64)).unwrap();
                pane.update(cx, |p, _| p.sheet().unwrap().doc.rewrite("Label", &[made]).unwrap()).unwrap();
            };
            // One version with the first label, and the second one is not saved.
            label(cx, 1, "FIRST");
            window.update(cx, |_, _, cx| pane.update(cx, |p, cx| p.save_all(cx))).unwrap().unwrap();
            let history = repo::History::new(dir.join(".history"), repo::Project::of(&file).unwrap());
            for _ in 0..100 {
                if history.last_save("sch").is_some() { break }
                cx.background_executor().timer(Duration::from_millis(50)).await;
            }
            assert_eq!(history.file(history.last_save("sch").unwrap(), "carrier.kicad_sch").unwrap().unwrap(), std::fs::read(&file).unwrap());
            label(cx, 2, "SECOND");
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.act(UiAction::ExecuteCommand("inspect.compare_with_history".into()), window, cx))).unwrap();
            until(cx, "the versions", &|p| p.prompt.is_some()).await;
            assert!(pane.update(cx, |p, _| p.prompt.as_ref().unwrap().value.starts_with("SCH Save, just now (")).unwrap());
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.answer(window, cx))).unwrap();
            until(cx, "the differences", &|p| p.resolution.is_some()).await;
            let pages = pane.update(cx, |p, _| p.resolution.take().unwrap().page_texts()).unwrap();
            assert_eq!(pages.len(), 1);
            assert!(pages[0].0 == "carrier.kicad_sch" && pages[0].1.contains("Added in Open Document (1)") && pages[0].1.contains("SECOND") && !pages[0].1.contains("FIRST"), "{pages:?}");
            // Without a change there is nothing that differs.
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.run(Command::Undo, window, cx))).unwrap();
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.act(UiAction::ExecuteCommand("inspect.compare_with_history".into()), window, cx))).unwrap();
            until(cx, "the versions again", &|p| p.prompt.is_some()).await;
            window.update(cx, |_, window, cx| pane.update(cx, |p, cx| p.answer(window, cx))).unwrap();
            until(cx, "no differences", &|p| p.resolution.is_some()).await;
            let pages = pane.update(cx, |p, _| p.resolution.take().unwrap().page_texts()).unwrap();
            assert!(!pages[0].1.contains("Added in Open Document (1)"), "{pages:?}");
            ended.set(true);
            cx.update(crate::window_test::finish).unwrap();
        }).detach();
    });
    assert!(done.get());
}
