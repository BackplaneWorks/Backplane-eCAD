//! Several views of one open document.
use super::*;
use crate::editors::tools::Edit;

fn sheet(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("kb-views-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("a.kicad_sch");
    std::fs::write(&file, r#"(kicad_sch (version 20250114) (generator "eeschema") (generator_version "9.0") (uuid "10000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols)
	(text "one" (exclude_from_sim no) (at 50 50 0) (effects (font (size 1.27 1.27))) (uuid "10000000-0000-4000-8000-000000000002"))
	(text "two" (exclude_from_sim no) (at 80 50 0) (effects (font (size 1.27 1.27))) (uuid "10000000-0000-4000-8000-000000000003"))
	(sheet_instances (path "/" (page "1"))) (embedded_fonts no))
"#).unwrap();
    file
}
fn left(doc: &mut Document) -> Vec<f64> {
    let _turn = doc.turn().unwrap();
    let mut all: Vec<f64> = doc.scene().unwrap().items().iter().filter(|i| i.shape.is_text()).map(|i| i.bounds()[0].round()).collect();
    all.sort_by(f64::total_cmp);
    all.dedup();
    all
}
fn moved(doc: &mut Document, at: XY, by: XY) {
    let id = doc.hit(at, 1.).unwrap().unwrap();
    doc.apply(&Edit::Move { ids: vec![id], delta: by }).unwrap();
}

#[test]
#[ignore = "requires the real Blood library"]
fn what_one_view_changes_all_views_have() {
    let file = sheet("edit");
    let mut a = Document::open_shared(&file).unwrap();
    let mut b = Document::open_shared(&file).unwrap();
    assert!(a.same_as(&b));
    let was = left(&mut a);
    assert_eq!(was, left(&mut b));
    assert!(!a.dirty() && !b.dirty());

    moved(&mut a, [51., 49.5], [0., 10.]);
    assert!(b.behind().unwrap() && b.dirty());
    assert_eq!(left(&mut a), left(&mut b));
    assert_eq!((a.steps(), b.steps()), ((true, false), (true, false)));
    assert_eq!(a.history().last(), b.history().last(), "one step has one number");

    // Undone in the other view, and done again in the first.
    b.undo().unwrap();
    left(&mut a);
    assert_eq!((a.steps(), b.steps()), ((false, true), (false, true)));
    assert!(!a.dirty() && !b.dirty());
    a.redo().unwrap();
    left(&mut b);
    assert_eq!((a.steps(), b.steps()), ((true, false), (true, false)));

    // Saved in one, saved in all.
    b.save().unwrap();
    assert!(!a.dirty() && !b.dirty() && !a.written_elsewhere() && !b.written_elsewhere());
    moved(&mut b, [81., 49.5], [0., 10.]);
    assert!(a.dirty());
    a.save().unwrap();
    assert!(!b.dirty());
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(text.matches("60 0)").count(), 2, "{text}");
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_save_without_changes_writes_nothing() {
    let file = sheet("unchanged");
    let mut doc = Document::open_shared(&file).unwrap();
    let first = Stamp::of(&file);
    doc.save_changed().unwrap();
    assert!(Stamp::of(&file) == first, "an unchanged file was written");
    moved(&mut doc, [51., 49.5], [0., 10.]);
    doc.save_changed().unwrap();
    let second = Stamp::of(&file);
    assert!(second != first && !doc.dirty());
    doc.save_changed().unwrap();
    assert!(Stamp::of(&file) == second);
    // A view that has yet to catch up: what the other one saved is not written again, what it did not save is.
    let mut late = Document::open_shared(&file).unwrap();
    moved(&mut doc, [51., 59.5], [0., 10.]);
    doc.save().unwrap();
    let third = Stamp::of(&file);
    assert!(third != second, "{third:?} after a save");
    assert!(late.behind().unwrap());
    late.save_changed().unwrap();
    assert!(Stamp::of(&file) == third, "a saved file was written again");
    moved(&mut doc, [51., 69.5], [0., 10.]);
    assert!(late.behind().unwrap());
    late.save_changed().unwrap();
    assert!(Stamp::of(&file) != third && !late.dirty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), doc.text().unwrap());
    // Someone else's file is not taken for saved.
    std::fs::write(&file, std::fs::read_to_string(&file).unwrap() + "\n").unwrap();
    assert!(doc.save_changed().is_err());
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// A child sheet that has yet to catch up is saved with the others only for what is not in its file.
#[test]
#[ignore = "requires the real Blood library"]
fn saving_all_sheets_writes_only_those_with_changes() {
    let (root_file, child_file) = (sheet("all-root"), sheet("all-child"));
    let mut root = Document::open_shared(&root_file).unwrap();
    let mut agent = Document::open_shared(&child_file).unwrap();
    let mut child = Document::open_shared(&child_file).unwrap();
    let first = Stamp::of(&root_file);
    moved(&mut agent, [51., 49.5], [0., 10.]);
    agent.save().unwrap();
    let saved = Stamp::of(&child_file);
    // Before it caught up it counts as changed, but no one is asked and nothing is written.
    assert!(child.behind().unwrap() && child.dirty() && !child.unsaved_now());
    moved(&mut agent, [51., 59.5], [0., 10.]);
    agent.save().unwrap();
    let again = Stamp::of(&child_file);
    assert!(again != saved && child.behind().unwrap());
    Document::save_each([&mut root, &mut child].into_iter()).unwrap();
    assert!(Stamp::of(&root_file) == first && Stamp::of(&child_file) == again, "a saved sheet was written again");
    // What is not saved is asked about and written.
    moved(&mut agent, [51., 69.5], [0., 10.]);
    assert!(child.behind().unwrap() && child.unsaved_now());
    moved(&mut root, [51., 49.5], [0., 10.]);
    moved(&mut agent, [51., 79.5], [0., 10.]);
    // The root cannot be written: the child still is, and the message names the root.
    let changed = std::fs::read_to_string(&root_file).unwrap() + "\n";
    std::fs::write(&root_file, &changed).unwrap();
    let why = Document::save_each([&mut root, &mut child].into_iter()).unwrap_err();
    assert!(why.starts_with("a.kicad_sch: "), "{why}");
    assert_eq!(std::fs::read_to_string(&root_file).unwrap(), changed);
    assert_eq!(std::fs::read_to_string(&child_file).unwrap(), agent.text().unwrap());
    for file in [root_file, child_file] {
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}

/// However many threads open it at once, by whatever name, it is open once.
#[test]
#[ignore = "requires the real Blood library"]
fn a_file_is_open_once() {
    let file = sheet("once");
    let odd = file.parent().unwrap().join(".").join("..").join(file.parent().unwrap().file_name().unwrap()).join("a.kicad_sch");
    for _ in 0..20 {
        let start = std::sync::Barrier::new(4);
        let all: Vec<Document> = std::thread::scope(|s| {
            let all: Vec<_> = (0..4).map(|i| {
                let (start, path) = (&start, if i % 2 == 0 { &file } else { &odd });
                s.spawn(move || {
                    start.wait();
                    Document::open_shared(path).unwrap()
                })
            }).collect();
            all.into_iter().map(|t| t.join().unwrap()).collect()
        });
        assert!(all.iter().all(|d| d.same_as(&all[0])));
    }
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

#[test]
#[ignore = "requires the real Blood library"]
fn a_document_stays_open_until_its_last_view_is_gone() {
    let file = sheet("close");
    let mut a = Document::open_shared(&file).unwrap();
    let mut b = Document::open_shared(&file).unwrap();
    moved(&mut a, [51., 49.5], [0., 10.]);
    // Given up, it counts no more, although it is freed later.
    assert!(!b.alone());
    a.withdraw();
    assert!(b.alone() && b.dirty());
    drop(a);
    assert!(b.alone() && b.dirty());
    moved(&mut b, [81., 49.5], [0., 10.]);
    let new = file.with_file_name("b.kicad_sch");
    let mut c = Document::open_shared(&file).unwrap();
    // It knows what was done before it was there.
    assert!(c.dirty() && c.steps() == (true, false) && c.history().last() == b.history().last());
    b.save_as(&new).unwrap();
    // Saved here before it has seen the new name, it still goes to the new file.
    let was = std::fs::read(&file).unwrap();
    c.save().unwrap();
    assert_eq!(std::fs::read(&file).unwrap(), was);
    assert_eq!(c.path(), new);
    assert!(!Document::open_shared(&file).unwrap().same_as(&c));
    assert!(!c.dirty());
    c.undo().unwrap();
    c.save().unwrap();
    left(&mut b);
    assert!(!b.dirty());

    // Written by someone else, it is read again, but not while changes would be lost.
    // A pane joins what is open all the same, and looks after the file itself.
    let text = std::fs::read_to_string(&new).unwrap();
    moved(&mut c, [81., 49.5], [0., 10.]);
    std::fs::write(&new, text.replace("\"two\"", "\"three\"")).unwrap();
    let mut d = Document::open_shared(&new).unwrap();
    assert!(d.same_as(&c) && d.dirty() && !c.superseded());
    d.undo().unwrap();
    assert!(!d.dirty() && d.steps() == (true, true));
    assert!(Document::join(&new).unwrap().same_as(&c) && !c.superseded());
    let e = Document::open_shared(&new).unwrap();
    assert!(!e.same_as(&c) && c.superseded() && !e.superseded());
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// A change that was refused, and so taken back at once, is offered for redoing in no view.
#[test]
#[ignore = "requires the real Blood library"]
fn a_refused_change_is_offered_nowhere() {
    let file = sheet("refused");
    let mut a = Document::open_shared(&file).unwrap();
    let mut b = Document::open_shared(&file).unwrap();
    moved(&mut a, [51., 49.5], [0., 10.]);
    a.take_back().unwrap();
    left(&mut b);
    assert_eq!((a.steps(), b.steps()), ((false, false), (false, false)));
    // Several files changed as one stay one step in the other view.
    let other = sheet("refused-2");
    let mut o = Document::open(&other).unwrap();
    steps::together(|| {
        moved(&mut a, [51., 49.5], [0., 10.]);
        moved(&mut o, [51., 49.5], [0., 10.]);
    });
    left(&mut b);
    assert_eq!(b.history().last(), o.history().last());
    for f in [file, other] {
        std::fs::remove_dir_all(f.parent().unwrap()).unwrap();
    }
}

/// A sheet that an agent changed while nobody had it open is drawn with the change from the start.
#[test]
#[ignore = "isolated process with the real Blood library"]
fn a_sheet_changed_before_it_is_opened_is_drawn_with_the_change() {
    use agents::{Answer, answer, field};
    let root = sheet("late-root");
    let child = root.with_file_name("c.kicad_sch");
    std::fs::copy(&root, &child).unwrap();
    let text = std::fs::read_to_string(&root).unwrap().replace("(sheet_instances", r#"(sheet (at 100 100) (size 20 20) (uuid "10000000-0000-4000-8000-000000000009") (property "Sheetname" "C" (at 100 99 0)) (property "Sheetfile" "c.kicad_sch" (at 100 121 0)))
	(sheet_instances"#);
    std::fs::write(&root, text).unwrap();
    let _root = Document::open_shared(&root).unwrap();
    let plain = left(&mut Document::open(&child).unwrap());
    let document = [vec![8, 1], field(3, &field(2, b"c.kicad_sch"))].concat();
    let body = [field(1, &field(1, &document)), field(2, &field(1, b"10000000-0000-4000-8000-000000000003"))].concat();
    let command = [field(1, b"type.googleapis.com/kiapi.common.commands.DeleteItems"), field(2, &body)].concat();
    let request = [field(1, &field(2, b"agent:test")), field(2, &command)].concat();
    let Answer::Reply(_) = answer(&request, std::time::Duration::from_secs(5)).unwrap() else { panic!("busy") };
    let apart: Vec<_> = unsaved_apart().unwrap().iter().map(|f| f.canonicalize().unwrap()).collect();
    assert_eq!(apart, [child.canonicalize().unwrap()]);
    let mut opened = Document::open_shared(&child).unwrap();
    let drawn = left(&mut opened);
    assert!(!opened.text().unwrap().contains("two") && opened.dirty());
    assert_eq!(drawn.len() + 1, plain.len(), "{plain:?} {drawn:?}");
    std::fs::remove_dir_all(root.parent().unwrap()).unwrap();
}

/// The document is edited, by the person and in another view, while its file is still being written.
#[test]
#[ignore = "requires the real Blood library"]
fn what_is_edited_during_a_save_stays_unsaved() {
    let file = sheet("behind");
    let mut a = Document::open_shared(&file).unwrap();
    let mut b = Document::open_shared(&file).unwrap();
    assert!(a.begin_save().unwrap().is_none(), "nothing to save");
    let was = std::fs::read_to_string(&file).unwrap();
    moved(&mut a, [51., 49.5], [0., 10.]);
    let first = a.text().unwrap();
    let mut saving = a.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), was, "not in place yet");
    moved(&mut b, [81., 49.5], [0., 10.]);
    a.finish_save(saving).unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), first);
    assert!(a.unsaved_now() && b.unsaved_now() && !a.written_elsewhere() && !b.written_elsewhere());
    // Taking back only the later step leads to what the file has.
    a.undo().unwrap();
    assert!(!a.unsaved_now());
    a.redo().unwrap();
    assert!(a.unsaved_now());

    // Taken back while it is written: every view knows that the file has the step.
    let mut saving = a.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    a.undo().unwrap();
    b.unsaved_now();
    a.finish_save(saving).unwrap();
    assert!(b.dirty() && a.dirty() && b.unsaved_now());
    a.redo().unwrap();
    assert!(!a.unsaved_now() && !b.unsaved_now());
    moved(&mut a, [51., 59.5], [0., 10.]);

    // Without an edit in between all is saved.
    let mut saving = a.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    a.finish_save(saving).unwrap();
    assert!(!a.unsaved_now() && !b.unsaved_now());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), b.text().unwrap());

    // Saved again before the first one is in place: the later one stays.
    moved(&mut a, [51., 69.5], [0., 10.]);
    let mut saving = a.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    moved(&mut b, [81., 59.5], [0., 10.]);
    b.save().unwrap();
    let last = std::fs::read_to_string(&file).unwrap();
    a.finish_save(saving).unwrap();
    assert!(std::fs::read_to_string(&file).unwrap() == last && !a.unsaved_now());

    // Another program writes the file meanwhile: it is not written over, and the change stays unsaved.
    moved(&mut a, [51., 79.5], [0., 10.]);
    let mut saving = a.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    std::fs::write(&file, "someone else").unwrap();
    assert!(a.finish_save(saving).unwrap_err().contains("changed on disk"));
    assert!(std::fs::read_to_string(&file).unwrap() == "someone else" && a.unsaved_now());
    assert!(a.begin_save().is_err());
    // Nothing is left beside it.
    assert_eq!(std::fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// An agent changes a document that is open here, saves it, and takes the change back, all before it is looked at again.
#[test]
#[ignore = "isolated process with the real Blood library"]
fn what_an_agent_takes_back_after_its_save_is_unsaved() {
    use agents::{Answer, answer, field, part};
    let file = sheet("agent-undo").canonicalize().unwrap();
    let mut doc = Document::open_shared(&file).unwrap();
    let ask = |kind: &str, body: Vec<u8>| {
        let any = [field(1, format!("type.googleapis.com/kiapi.{kind}").as_bytes()), field(2, &body)].concat();
        let request = [field(1, &field(2, b"agent:test")), field(2, &any)].concat();
        let Answer::Reply(r) = answer(&request, std::time::Duration::from_secs(5)).unwrap() else { panic!("{kind} waits") };
        assert!(part(&r, 2).unwrap().starts_with(&[8, 1]), "{kind}: {}", String::from_utf8_lossy(&r));
        String::from_utf8_lossy(&r).into_owned()
    };
    let document = [vec![8, 1], field(4, file.to_str().unwrap().as_bytes())].concat();
    ask("common.commands.GetOpenDocuments", vec![8, 1]);
    assert!(!doc.unsaved_now());
    let was = std::fs::read_to_string(&file).unwrap();
    ask("common.commands.DeleteItems", [field(1, &field(1, &document)), field(2, &field(1, b"10000000-0000-4000-8000-000000000003"))].concat());
    ask("common.commands.SaveDocument", field(1, &document));
    let saved = std::fs::read_to_string(&file).unwrap();
    assert!(was.contains("two") && !saved.contains("two"));
    let undone = ask("backplane.v2.UndoActor", field(1, serde_json::json!({"doc_id": file}).to_string().as_bytes()));
    assert!(doc.unsaved_now(), "the file has the change and the document has not: {undone}");
    assert!(doc.text().unwrap().contains("two"));
    doc.save_changed().unwrap();
    assert!(std::fs::read_to_string(&file).unwrap().contains("two") && !doc.unsaved_now());
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}

/// An agent changes the layers of a board, which puts another document in its place with revisions from 0.
#[test]
#[ignore = "isolated process with the real Blood library"]
fn a_board_replaced_during_a_save_is_not_taken_for_the_saved_one() {
    use agents::{Answer, answer, field, part};
    let file = sheet("replaced").canonicalize().unwrap().with_file_name("b.kicad_pcb");
    std::fs::write(&file, r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0") (general (thickness 1.6) (legacy_teardrops no)) (paper "A4")
        (layers (0 "F.Cu" signal) (2 "B.Cu" signal) (1 "F.Mask" user) (3 "B.Mask" user) (25 "Edge.Cuts" user)) (setup) (net 0 "") (embedded_fonts no))"#).unwrap();
    let mut doc = Document::open_shared(&file).unwrap();
    let document = [vec![8, 3], field(4, file.file_name().unwrap().to_str().unwrap().as_bytes())].concat();
    let ask = |kind: &str, body: Vec<u8>| {
        let any = [field(1, format!("type.googleapis.com/kiapi.{kind}").as_bytes()), field(2, &body)].concat();
        let request = [field(1, &field(2, b"agent:test")), field(2, &any)].concat();
        let Answer::Reply(r) = answer(&request, std::time::Duration::from_secs(5)).unwrap() else { panic!("{kind} waits") };
        assert!(part(&r, 2).unwrap().starts_with(&[8, 1]), "{kind}: {}", String::from_utf8_lossy(&r));
    };
    let layers = |copper: u8| ask("board.commands.SetBoardEnabledLayers", [field(1, &document), vec![16, copper]].concat());
    ask("common.commands.GetOpenDocuments", vec![8, 3]);
    let disk = || std::fs::read_to_string(&file).unwrap();
    let was = disk();
    layers(4);
    assert!(doc.unsaved_now());
    // Replaced again while the first one is written.
    let mut saving = doc.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    // Revert asks about the one and must not take the other for it.
    let asked = doc.mark();
    layers(6);
    assert!(doc.unsaved_now() && doc.mark() != asked, "both are at revision {}", asked.0);
    assert!(doc.finish_save(saving).is_err() && disk() == was && doc.unsaved_now());
    let mut saving = doc.begin_save().unwrap().unwrap();
    saving.write().unwrap();
    doc.finish_save(saving).unwrap();
    assert!(disk().contains("In4.Cu") && !doc.unsaved_now());
    // And from what is saved.
    layers(8);
    assert!(doc.unsaved_now());
    doc.save_changed().unwrap();
    assert!(disk().contains("In6.Cu") && !doc.unsaved_now());
    std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
}
