use super::*;

const ROOT: &str = r#"(kicad_sch (version 20260101) (generator "eeschema") (uuid "10000000-0000-4000-8000-000000000001") (paper "A4") (lib_symbols)
	(sheet_instances (path "/" (page "1")))
	(net_chain "CLK" (from "U1" "1") (to "U2" "3") (net_class "Fast") (color 255 0 0 0.5) (nets "/A" "/B"))
	(net_chain "DATA" (from "U1" "2") (to "U2" "4") (nets "/D"))
)"#;

struct Open {
    dir: tempfile::TempDir,
    s: BoardSetup,
}
impl Open {
    fn with(project: Value, usual: Value, old: Vec<(String, Vec<String>)>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("a.kicad_sch");
        std::fs::write(&root, ROOT).unwrap();
        std::fs::write(root.with_extension("kicad_pro"), project_text(&project).unwrap()).unwrap();
        let s = BoardSetup::open_sheets(&root, ROOT, usual, old).unwrap();
        Self { dir, s }
    }
    fn new(project: Value) -> Self {
        Self::with(project, Value::Null, vec![])
    }
    fn put(&mut self, cell: Cell, text: &str) -> Option<String> {
        self.act(Action::Edit(cell));
        self.s.paste(text);
        self.s.key("enter", false, false, None);
        let why = self.s.error.clone();
        if why.is_some() {
            self.s.key("escape", false, false, None);
        }
        why
    }
    fn act(&mut self, action: Action) {
        self.s.act_on(action, None);
    }
    fn done(&mut self, action: Action) {
        self.act(action);
        assert_eq!(self.s.error, None);
    }
    fn saved(&mut self) -> Value {
        self.done(Action::Save);
        assert!(!self.s.is_open);
        project_of(&self.dir.path().join("a.kicad_sch")).unwrap()
    }
    fn now(&self, table: Table, row: usize, column: usize) -> String {
        self.s.text(Cell(table, row, column))
    }
}
fn look(key: &str) -> Cell {
    Cell(Table::SheetFormat, sheets::FORMATTING.iter().position(|c| c.key == key).unwrap(), 0)
}
fn all_ticks(parts: usize) -> [bool; 15] {
    std::array::from_fn(|n| n < parts)
}

#[test]
fn schematic_formatting_keeps_the_rest_of_the_project() {
    let mut o = Open::new(json!({ "board": { "a": 1 }, "schematic": { "drawing": { "default_line_thickness": 4.0, "operating_point_overlay_v_range": "weird", "other": 3 }, "meta": { "version": 1 } } }));
    for (key, shown) in [("default_text_size", "50"), ("label_size_ratio", "37.5"), ("overbar_offset_ratio", "123"), ("hop_over_size_choice", "none"), ("junction_size_choice", "default"), ("operating_point_overlay_i_range", "Auto"), ("intersheets_ref_prefix", "[")] {
        assert_eq!(o.s.text(look(key)), shown, "{key}");
    }
    assert_eq!(o.put(look("default_text_size"), "1.524 mm"), None);
    assert_eq!(o.put(look("text_offset_ratio"), "20 %"), None);
    // A figure from before that KiCad would not take any more stays until it is changed.
    assert_eq!(o.s.text(look("default_line_thickness")), "4");
    assert!(o.put(look("default_line_thickness"), "3").is_some());
    assert!(o.put(look("/schematic/connection_grid_size"), "24").is_some());
    assert!(o.put(look("operating_point_overlay_v_precision"), "11").is_some());
    o.done(Action::Edit(look("hop_over_size_choice")));
    o.done(Action::Edit(look("operating_point_overlay_i_range")));
    assert_eq!(o.put(look("intersheets_ref_suffix"), ""), None);
    let new = o.saved();
    let drawing = &new["schematic"]["drawing"];
    assert_eq!(new["board"], json!({ "a": 1 }));
    assert_eq!((&drawing["default_text_size"], &drawing["text_offset_ratio"], &drawing["default_line_thickness"]), (&json!(60.0), &json!(0.2), &json!(4.0)));
    assert_eq!((&drawing["hop_over_size_choice"], &drawing["operating_point_overlay_i_range"], &drawing["intersheets_ref_suffix"]), (&json!(1), &json!("fA"), &json!("")));
    assert_eq!((&drawing["operating_point_overlay_v_range"], &drawing["other"]), (&json!("weird"), &json!(3)));
    // What was not touched is still left to KiCad.
    assert!(drawing.get("junction_size_choice").is_none());
}
#[test]
fn the_persons_own_settings_stand_in_and_are_not_written() {
    let usual = json!({
        "drawing": { "default_text_size": 75.0, "junction_size_choice": 4, "hop_over_size_choice": 0, "default_line_thickness": 9999.0 },
        "find_replace": { "intersheets_ref_show": true, "intersheets_ref_own_page": false },
        "remote_symbols": { "intersheets_ref_prefix": "<" },
    });
    let mut o = Open::with(json!({}), usual, vec![]);
    for (key, shown) in [("default_text_size", "75"), ("junction_size_choice", "large"), ("hop_over_size_choice", "none"), ("default_line_thickness", "6"), ("intersheets_ref_show", "yes"), ("intersheets_ref_own_page", "no"), ("intersheets_ref_prefix", "<"), ("intersheets_ref_suffix", "]")] {
        assert_eq!(o.s.text(look(key)), shown, "{key}");
    }
    assert!(!o.s.changed());
    assert_eq!(o.saved(), json!({}));
}
#[test]
fn an_old_margin_is_parted_and_another_writer_is_noticed() {
    let mut o = Open::new(json!({ "schematic": { "drawing": { "text_offset_ratio": 0.2 }, "meta": { "version": 0 } } }));
    assert_eq!(o.s.text(look("label_size_ratio")), "20");
    assert!(!o.s.changed());
    assert_eq!(o.put(look("text_offset_ratio"), "10"), None);
    let file = o.dir.path().join("a.kicad_pro");
    let was = std::fs::read(&file).unwrap();
    std::fs::write(&file, "{}").unwrap();
    o.act(Action::Save);
    assert!(o.s.is_open && o.s.error.as_ref().unwrap().contains("another program"));
    std::fs::write(&file, was).unwrap();
    let new = o.saved();
    assert_eq!(new["schematic"], json!({ "drawing": { "label_size_ratio": 0.2, "text_offset_ratio": 0.1 }, "meta": { "version": 1 } }));
}
#[test]
fn annotation_and_comparison_are_kicads_keys() {
    let mut o = Open::new(json!({}));
    assert_eq!((0..7).map(|r| o.now(Table::Annotation, r, 0)).collect::<Vec<_>>(), ["A", "by X position", "first free after", "0", "yes", "no", "yes"]);
    for _ in 0..4 {
        o.done(Action::Edit(Cell(Table::Annotation, 0, 0)));
    }
    assert_eq!(o.now(Table::Annotation, 0, 0), ".1");
    for row in [1, 2, 4, 5, 6] {
        o.done(Action::Edit(Cell(Table::Annotation, row, 0)));
    }
    assert!(o.put(Cell(Table::Annotation, 3, 0), "2.5").is_some());
    assert_eq!(o.put(Cell(Table::Annotation, 3, 0), "5000"), None);
    let on: Vec<bool> = (0..12).map(|r| o.now(Table::Compare, r, 0) == "yes").collect();
    assert_eq!(on, [true, false, true, false, false, false, false, true, true, false, false, true]);
    o.done(Action::Edit(Cell(Table::Compare, 1, 0)));
    let new = o.saved();
    assert_eq!(new["schematic"], json!({
        "annotate_start_num": 5000, "annotation": { "increment_pasted_suffix": false, "method": 1, "reused_sheet_suffixes": true, "sort_order": 1 },
        "compare_symbols": { "extra_fields": true }, "reuse_designators": false, "subpart_first_id": 49, "subpart_id_separator": 46,
    }));
}
#[test]
fn field_names_are_templates_of_their_own() {
    let old = r#"(templatefields (field (name "MPN") visible) (field (name "Link") url))"#;
    let mut o = Open::new(json!({ "schematic": { "drawing": { "field_names": old } } }));
    assert_eq!((o.now(Table::FieldName, 0, 0), o.now(Table::FieldName, 0, 1), o.now(Table::FieldName, 1, 2)), ("MPN".into(), "yes".into(), "yes".into()));
    o.done(Action::Add(Table::FieldName));
    assert_eq!(o.now(Table::FieldName, 2, 0), "Untitled Field");
    for bad in ["", "MPN", "value"] {
        assert!(o.put(Cell(Table::FieldName, 2, 0), bad).is_some(), "{bad}");
    }
    assert_eq!(o.put(Cell(Table::FieldName, 2, 0), " Supplier "), None);
    o.done(Action::Move(Table::FieldName, 2, true));
    o.done(Action::Move(Table::FieldName, 0, true));
    o.done(Action::Remove(Table::FieldName, 0));
    assert_eq!(o.saved()["schematic"]["drawing"]["field_names"], json!([{ "name": "Supplier", "url": false, "visible": false }, { "name": "Link", "url": true, "visible": false }]));
}
#[test]
fn the_pin_map_stays_the_same_both_ways() {
    let mut o = Open::new(json!({}));
    assert_eq!((o.now(Table::PinMap, 1, 1), o.now(Table::PinMap, 3, 1), o.now(Table::PinMap, 1, 0)), ("error".into(), "warning".into(), "ok".into()));
    assert!(!o.s.open_to(Cell(Table::PinMap, 1, 2)));
    o.done(Action::Edit(Cell(Table::PinMap, 1, 0)));
    let map = o.saved()["erc"]["pin_map"].clone();
    assert_eq!((map.as_array().unwrap().len(), &map[1][0], &map[0][1], &map[1][1], &map[11][3]), (12, &json!(1), &json!(1), &json!(2), &json!(2)));
}
#[test]
#[ignore = "needs KICAD_SOURCE"]
fn the_pin_map_is_that_of_kicads_source() {
    let source = std::fs::read_to_string(Path::new(&std::env::var("KICAD_SOURCE").unwrap()).join("eeschema/erc/erc_settings.cpp")).unwrap();
    let table = source.split("m_defaultPinMap[").nth(1).unwrap().split("};").next().unwrap();
    let rows: Vec<Vec<&str>> = table.lines().filter(|l| l.starts_with("/*") && l.contains('{')).map(|l| l.split('{').nth(1).unwrap().split('}').next().unwrap().split(',').map(str::trim).collect()).collect();
    assert_eq!(rows.len(), 12);
    let o = Open::new(json!({}));
    for (a, row) in rows.iter().take(11).enumerate() {
        for (b, word) in row.iter().take(a + 1).enumerate() {
            let wanted = match *word { "OK" => "ok", "WAR" => "warning", _ => "error" };
            assert_eq!(o.now(Table::PinMap, a, b), wanted, "{a} {b}");
        }
    }
}
#[test]
fn wires_of_a_class_take_the_default_ones() {
    let mut o = Open::new(json!({ "net_settings": { "classes": [{ "name": "Default", "priority": 2147483647, "wire_width": 8 }, { "name": "Power", "priority": 0, "bus_width": 20, "line_style": 1, "via_diameter": 0.2, "via_drill": 0.3, "schematic_color": "rgba(0, 0, 0, 0.000)" }] } }));
    let of = |o: &Open, r: usize| (1..5).map(|c| o.now(Table::Wire, r, c)).collect::<Vec<_>>();
    assert_eq!((of(&o, 0), of(&o, 1)), (vec!["8".into(), "12".into(), String::new(), "solid".into()], vec![String::new(), "20".into(), String::new(), "dashed".into()]));
    assert_eq!(o.s.inherited(Cell(Table::Wire, 1, 1)).as_deref(), Some("8"));
    assert_eq!(o.put(Cell(Table::Wire, 1, 1), "10"), None);
    assert_eq!(o.put(Cell(Table::Wire, 1, 2), ""), None);
    assert_eq!(o.put(Cell(Table::Wire, 1, 3), "#ff8000"), None);
    assert!(o.put(Cell(Table::Wire, 1, 3), "orange-ish").is_some());
    // Dotted, dash-dot, dash-dot-dot, and none of its own.
    for _ in 0..4 {
        o.done(Action::Edit(Cell(Table::Wire, 1, 4)));
    }
    o.done(Action::Add(Table::Wire));
    assert_eq!(o.put(Cell(Table::Wire, 2, 0), "Slow"), None);
    o.done(Action::Raise(2));
    let new = o.saved();
    assert_eq!(new["net_settings"]["classes"][1], json!({ "name": "Power", "priority": 1, "schematic_color": "rgb(255, 128, 0)", "via_diameter": 0.2, "via_drill": 0.3, "wire_width": 10 }));
    assert_eq!((&new["net_settings"]["classes"][2]["name"], &new["net_settings"]["classes"][2]["priority"]), (&json!("Slow"), &json!(0)));
}
#[test]
fn bus_aliases_are_edited_and_those_of_old_sheets_move_to_the_project() {
    let old = vec![("MEM".to_owned(), vec!["A[0..3]".to_owned()])];
    let start = json!({ "meta": { "version": 3 }, "schematic": { "bus_aliases": {} } });
    let mut o = Open::with(start.clone(), Value::Null, old.clone());
    assert!(!o.s.changed());
    o.done(Action::Add(Table::Alias));
    assert!(o.put(Cell(Table::Alias, 1, 0), "MEM").is_some());
    assert_eq!(o.put(Cell(Table::Alias, 1, 0), "SPI/1"), None);
    o.done(Action::Add(Table::Member(1)));
    o.act(Action::Save);
    assert_eq!((o.s.error.is_some(), o.s.tab), (true, Tab::Aliases));
    assert_eq!(o.put(Cell(Table::Member(1), 0, 0), "SCK"), None);
    assert_eq!(o.saved()["schematic"]["bus_aliases"], json!({ "MEM": ["A[0..3]"], "SPI/1": ["SCK"] }));
    // Without the last one the old ones of the sheets must not come back.
    let mut o = Open::with(start, Value::Null, old);
    o.done(Action::Remove(Table::Alias, 0));
    let new = o.saved();
    assert_eq!((&new["schematic"]["bus_aliases"], &new["meta"]["version"]), (&json!({}), &json!(4)));
    assert_eq!(crate::engine::project_aliases(&new), Some(vec![]));
}
fn changed_chains() -> Open {
    let mut o = Open::new(json!({ "net_settings": { "classes": [{ "name": "Default" }, { "name": "Fast" }, { "name": "Slow" }], "net_chain_classes": { "CLK": "Bus", "DATA": "Bus" } } }));
    let of = |o: &Open, r: usize| (0..5).map(|c| o.now(Table::Chain, r, c)).collect::<Vec<_>>();
    assert_eq!(of(&o, 0), ["CLK", "2", "Bus", "Fast", "rgba(255, 0, 0, 0.500)"]);
    assert_eq!((o.now(Table::ChainClass, 0, 0), o.now(Table::ChainClass, 0, 1)), ("Bus".into(), "2".into()));
    for bad in ["DATA", "a b", "it's", ""] {
        assert!(o.put(Cell(Table::Chain, 0, 0), bad).is_some(), "{bad}");
    }
    assert_eq!(o.put(Cell(Table::Chain, 0, 0), "CLOCK"), None);
    assert_eq!(o.put(Cell(Table::ChainClass, 0, 0), "Memory"), None);
    assert_eq!(o.put(Cell(Table::Chain, 1, 2), "Other"), None);
    assert_eq!(o.put(Cell(Table::Chain, 0, 3), ""), None);
    assert_eq!(o.put(Cell(Table::Chain, 1, 3), "slo"), None);
    assert!(o.put(Cell(Table::Chain, 1, 3), "Nowhere").is_some());
    assert_eq!(o.put(Cell(Table::Chain, 0, 4), "#0000ff"), None);
    assert_eq!((o.s.rows(Table::ChainClass), o.s.changes_sheet()), (2, true));
    // Not without the sheet, and then nothing is written.
    o.act(Action::Save);
    assert!(o.s.error.is_some() && o.s.is_open);
    o
}
#[test]
fn net_chains_take_names_classes_and_colors() {
    let o = changed_chains();
    let of = |r: usize| (0..5).map(|c| o.now(Table::Chain, r, c)).collect::<Vec<_>>();
    assert_eq!((of(0), of(1)), (["CLOCK", "2", "Memory", "", "rgb(0, 0, 255)"].map(String::from).to_vec(), ["DATA", "1", "Other", "Slow", ""].map(String::from).to_vec()));
    assert_eq!(o.s.chain_nets(0), ["/A", "/B"]);
}
#[test]
#[ignore = "requires the real Blood library"]
fn net_chains_are_saved_in_the_root_sheet_and_their_classes_in_the_project() {
    let mut o = changed_chains();
    let root = o.dir.path().join("a.kicad_sch");
    let mut doc = Document::open(&root).unwrap();
    assert!(o.s.act_on(Action::Save, Some(&mut doc)), "{:?}", o.s.error);
    let chains = sheets::chains_in(&sexpr::parse(&doc.text().unwrap()).unwrap());
    let texts: Vec<String> = chains.iter().map(Sexpr::compact).collect();
    assert_eq!(texts, [r#"(net_chain "CLOCK" (from "U1" "1") (to "U2" "3") (color 0 0 255 1) (nets "/A" "/B"))"#, r#"(net_chain "DATA" (from "U1" "2") (to "U2" "4") (nets "/D") (net_class "Slow"))"#]);
    assert_eq!(project_of(&root).unwrap()["net_settings"]["net_chain_classes"], json!({ "CLOCK": "Memory", "DATA": "Other" }));
    // A chain that is gone leaves its class.
    let text = doc.text().unwrap();
    let mut again = BoardSetup::open_sheets(&root, &text, Value::Null, vec![]).unwrap();
    again.act_on(Action::Remove(Table::Chain, 0), None);
    again.act_on(Action::Save, Some(&mut doc));
    assert_eq!(again.error, None);
    assert_eq!(sheets::chains_in(&sexpr::parse(&doc.text().unwrap()).unwrap()).len(), 1);
    assert_eq!(project_of(&root).unwrap()["net_settings"]["net_chain_classes"], json!({ "DATA": "Other" }));
}
#[test]
fn settings_come_from_another_project() {
    let mut o = Open::new(json!({ "text_variables": { "A": "1" }, "schematic": { "annotate_start_num": 7, "bom_presets": [{ "name": "Mine" }] } }));
    let other = o.dir.path().join("b.kicad_pro");
    let from = json!({
        "text_variables": { "B": "2" }, "erc": { "rule_severities": { "endpoint_off_grid": "ignore" }, "pin_map": [[2]] },
        "net_settings": { "classes": [{ "name": "Default" }, { "name": "HV" }], "netclass_patterns": [{ "netclass": "HV", "pattern": "H*" }] },
        "schematic": { "bus_aliases": { "X": ["Y"] }, "bom_presets": [{ "name": "Theirs" }], "connection_grid_size": 25.0, "drawing": { "default_text_size": 70.0, "field_names": "(templatefields (field (name \"MPN\")))" } },
    });
    std::fs::write(&other, from.to_string()).unwrap();
    o.s.pick(Some(o.dir.path().join("b.kicad_pcb")));
    assert!(o.s.error.is_some());
    o.s.pick(Some(o.dir.path().join("a.kicad_pro")));
    o.done(Action::Tick(3));
    o.act(Action::Import);
    assert!(o.s.error.as_ref().unwrap().contains("open"));
    o.s.pick(Some(other));
    o.done(Action::Import);
    // Only what was ticked.
    assert_eq!((o.now(Table::BomPreset, 0, 0), o.now(Table::Annotation, 3, 0)), ("Theirs".into(), "7".into()));
    assert_eq!(o.s.import_parts().len(), 11);
    o.s.ticks = all_ticks(11);
    o.done(Action::Import);
    let mut wanted = from;
    wanted["schematic"]["drawing"]["field_names"] = json!([{ "name": "MPN", "url": false, "visible": false }]);
    assert_eq!(o.saved(), wanted);
}
#[test]
fn only_what_a_schematic_has_is_looked_at() {
    let mut o = Open::new(json!({ "net_settings": { "classes": [{ "name": "Default", "via_diameter": 0.2, "via_drill": 0.3 }], "netclass_patterns": [] } }));
    o.done(Action::Add(Table::Pattern));
    o.act(Action::Save);
    assert_eq!((o.s.error.is_some(), o.s.tab), (true, Tab::Classes));
    assert_eq!(o.put(Cell(Table::Pattern, 0, 0), "V*"), None);
    o.act(Action::Elsewhere("tools.text_variables"));
    assert!(o.s.is_open && o.s.error.as_ref().unwrap().contains("Schematic Setup"));
    assert_eq!(o.s.title(), "Schematic Setup");
    o.saved();
}
