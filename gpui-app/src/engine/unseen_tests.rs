use super::*;

const SHEET: &str = r#"(kicad_sch (version 20250610) (uuid "r") (paper "A4")
 (lib_symbols (symbol "L:A" (property "Reference" "U" (at 0 0 0)) (symbol "A_0_1" (rectangle (start 0 0) (end 1 1)))
  (symbol "A_1_1" (pin input line (at 0 0 0) (length 1) (name "IN") (number "1")) (pin input line hide (at 0 2 0) (length 1) (name "OLD") (number "2")) (pin input line (at 0 4 0) (length 1) (hide yes) (name "NEW") (number "3")))))
 (wire (pts (xy 0 0) (xy 1 1)))
 (symbol (lib_id "L:A") (at 10 10 0) (uuid "s") (property "Reference" "hide" (at 0 0 0) (effects (font (size 1 1)))) (property "Value" "10k" (at 0 0 0) (hide yes) (effects)) (property "Old" "x" (at 0 0 0) (effects (font (size 1 1)) hide)) (property private "Own" "y" (at 0 0 0) (hide yes) (effects)))
 (label "N" (at 5 5 0) (effects) (uuid "l") (property "Class" "HV" (at 6 6 0) (show_name yes) (hide yes) (effects (justify left)))))"#;

fn seen(n: &Sexpr) -> Vec<String> {
    n.get("symbol").unwrap().all("property").filter(|p| !hidden(p)).map(|p| p.arg(0)).collect()
}
#[test]
fn only_what_is_hidden_is_left() {
    let whole = sexpr::parse(SHEET).unwrap();
    let pins = |n: &Sexpr| n.at(&["lib_symbols", "symbol"]).unwrap().all("symbol").flat_map(|u| u.all("pin").map(|p| (p.get("name").unwrap().arg(0), p.flag("hide")))).collect::<Vec<_>>();
    let both = left(&whole, true, true);
    assert_eq!(pins(&both), [("OLD".to_owned(), false), ("NEW".to_owned(), false)]);
    assert_eq!(seen(&both), ["Value", "Old"]);
    assert_eq!(both.get("text").unwrap().arg(0), "Class: HV");
    assert!(both.get("wire").is_none() && both.get("label").is_none() && !both.compact().contains("rectangle"));
    let only = left(&whole, true, false);
    assert!(seen(&only).is_empty() && only.get("text").is_none() && pins(&only).len() == 2);
    assert!(pins(&left(&whole, false, true)).is_empty());
}
#[test]
fn a_rule_area_that_does_more_than_carry_labels_stays() {
    let area = |rules: &str| sexpr::parse(&format!("(rule_area {rules} (polyline (pts (xy 0 0) (xy 10 0) (xy 10 10) (xy 0 10))))")).unwrap();
    let plain = area("(exclude_from_sim no) (in_bom yes) (on_board yes) (dnp no)");
    assert!(only_carries(&plain, &[[5., 0.]]) && only_carries(&plain, &[[0., 5.]]));
    // One that is not on its edge does not make it theirs.
    assert!(!only_carries(&plain, &[[5., 5.], [5., 0.001]]));
    for rules in ["(exclude_from_sim yes) (in_bom yes) (on_board yes) (dnp no)", "(exclude_from_sim no) (in_bom no) (on_board yes) (dnp no)", "(exclude_from_sim no) (in_bom yes) (on_board no) (dnp no)", "(exclude_from_sim no) (in_bom yes) (on_board yes) (dnp yes)"] {
        assert!(!only_carries(&area(rules), &[[5., 0.]]), "{rules}");
    }
}
/// `KICAD_TEST_UNSEEN`: a folder with sheets made by KiCad.
#[test]
#[ignore = "requires KICAD_TEST_UNSEEN and the real Blood library"]
fn hidden_things_of_real_sheets_are_drawn() {
    for file in fs::read_dir(std::env::var("KICAD_TEST_UNSEEN").unwrap()).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "kicad_sch")) {
        let mut doc = Document::open(&file).unwrap();
        let start = std::time::Instant::now();
        let (pins, fields) = (doc.unseen(true, true, false).unwrap(), doc.unseen(false, true, true).unwrap());
        let took = start.elapsed();
        let mut said: Vec<String> = pins.iter().chain(&fields).filter_map(|i| match &i.shape {
            Shape::Text(_, s, ..) | Shape::Strokes(_, _, _, s) => Some(s.clone()),
            _ => None,
        }).collect();
        said.dedup();
        said.truncate(12);
        let scene = doc.scene().unwrap();
        let directives = scene.classes.iter().filter(|c| **c != 0).count();
        println!("{}: {} pin shapes, {} field shapes, {directives} directive shapes of {}, {took:?} {said:?}", file.file_name().unwrap().to_string_lossy(), pins.len(), fields.len(), scene.items().len());
        assert!(pins.iter().chain(&fields).all(|i| i.id == 0 && i.color == HIDDEN));
    }
}
/// The rule areas of `component_classes.kicad_sch` are there for their labels, until one has a rule of its own.
#[test]
#[ignore = "requires KICAD_TEST_UNSEEN and the real Blood library"]
fn what_goes_with_the_directive_labels_cannot_be_picked() {
    let file = Path::new(&std::env::var("KICAD_TEST_UNSEEN").unwrap()).join("component_classes.kicad_sch");
    let text = fs::read_to_string(&file).unwrap();
    let whole = sexpr::parse(&text).unwrap();
    let (areas, flag) = (whole.all("rule_area").count(), whole.get("netclass_flag").unwrap().xy("at").unwrap());
    let corner = whole.get("rule_area").unwrap().at(&["polyline", "pts", "xy"]).unwrap();
    let corner = [corner.num(0).unwrap(), corner.num(1).unwrap()];
    let dir = std::env::temp_dir().join(format!("unseen-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut left = vec![];
    for ruled in [false, true] {
        let mut whole = whole.clone();
        if ruled {
            whole.get_mut("rule_area").unwrap().set(list("dnp", [atom("yes")]));
        }
        let path = dir.join(format!("{ruled}.kicad_sch"));
        fs::write(&path, whole.to_file()).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let mut scene = doc.scene().unwrap();
        let hits = |doc: &mut Document, scene: &Scene| [flag, corner].map(|p| doc.hits_seen(p, 0.1, scene).unwrap().len());
        let shown = hits(&mut doc, &scene);
        assert!(shown.iter().all(|n| *n > 0), "{shown:?}");
        scene.veiled = class::DIRECTIVES;
        let ids: std::collections::HashSet<u64> = scene.items().iter().zip(scene.classes.iter()).filter(|(_, c)| **c != 0).map(|(i, _)| i.id).collect();
        left.push(ids.len());
        let away = hits(&mut doc, &scene);
        assert!(away[0] < shown[0] && (away[1] == shown[1]) == ruled, "{ruled}: {shown:?} {away:?}");
    }
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!((left[0], left[1]), (whole.all("netclass_flag").count() + areas, left[0] - 1));
}
