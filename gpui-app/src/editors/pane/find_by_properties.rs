//! KiCad's Find by Properties (`pcbnew.EditorControl.findByProperties`,
//! `board_editor_control.cpp:677-680`, `dialog_find_by_properties.cpp:790-925`).
//!
//! Selects board items matching the chosen property filters (type, layer, net glob, exact nm
//! width/diameter, footprint reference/value globs, and locked state), with optional
//! clear-existing and zoom-to-fit.
use super::*;
use crate::editors::sexpr::{self, Sexpr};
use crate::engine::{Class, Line};
use crate::review_focus::glob;
use std::collections::HashMap;

const TYPE_FIELD: &str = "Item type";
const LAYER_FIELD: &str = "Layer";
const NET_FIELD: &str = "Net (glob, e.g. GND*)";
const REF_FIELD: &str = "Reference (glob, e.g. R*)";
const VAL_FIELD: &str = "Value (glob, e.g. 10k*)";
const LOCK_FIELD: &str = "Locked state";
const DESELECT_FIELD: &str = "Deselect non-matching items";
const ZOOM_FIELD: &str = "Zoom to fit selection";

fn size_field_label(unit: LengthUnit) -> &'static str {
    match unit {
        LengthUnit::Mm => "Width / Diameter (mm)",
        LengthUnit::Mil => "Width / Diameter (mil)",
        LengthUnit::In => "Width / Diameter (in)",
    }
}

const ANY: &str = "Any";
const TYPES: [&str; 7] = [
    ANY,
    "Tracks",
    "Vias",
    "Footprints",
    "Zones",
    "Drawings",
    "Texts",
];
const LOCK_CHOICES: [&str; 3] = [ANY, "Locked only", "Unlocked only"];

#[derive(Clone, Debug)]
pub(super) struct BoardItemRow {
    pub line: Line,
    pub reference: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct FindFilter {
    pub item_type: String,
    pub layer: String,
    pub net_glob: String,
    pub size_nm: Option<i64>,
    pub ref_glob: String,
    pub val_glob: String,
    pub locked: Option<bool>,
}

fn mm_to_nm(v: f64) -> i64 {
    (v * 1_000_000.0).round() as i64
}

const MAX_SIZE_MM: f64 = 2147.0;
const MAX_SIZE_NM: i64 = 2_147_000_000;

fn parse_optional_length_nm(raw: &str, unit: LengthUnit) -> Result<Option<i64>, String> {
    let s = raw.trim();
    if s.is_empty() {
        return Ok(None);
    }
    let v = crate::engine::length_in(s, unit).map_err(|e| format!("Width / Diameter: {e}"))?;
    if !v.is_finite() || v <= 0.0 || v > MAX_SIZE_MM + 1.0 {
        return Err(format!(
            "Width / Diameter '{s}' must be greater than 0 and at most {}.",
            tool_options::shown(MAX_SIZE_MM, unit)
        ));
    }
    let nm = mm_to_nm(v);
    if nm <= 0 {
        return Err(format!("Width / Diameter '{s}' must be at least 1 nm."));
    }
    if nm > MAX_SIZE_NM {
        return Err(format!(
            "Width / Diameter '{s}' must be greater than 0 and at most {}.",
            tool_options::shown(MAX_SIZE_MM, unit)
        ));
    }
    Ok(Some(nm))
}

#[cfg(test)]
fn parse_optional_mm_nm(raw: &str) -> Result<Option<i64>, String> {
    parse_optional_length_nm(raw, LengthUnit::Mm)
}

fn class_matches_type(class: Class, item_type: &str) -> bool {
    match item_type {
        "" | ANY => true,
        "Tracks" => class == Class::Track,
        "Vias" => class.via(),
        "Footprints" => class == Class::Footprint,
        "Zones" => class == Class::Zone || class == Class::Teardrop,
        "Drawings" => class == Class::Shape,
        "Texts" => class == Class::Text,
        _ => false,
    }
}

/// Evaluate `filter` against `items` and return matching item IDs in deterministic order.
/// Uses `Line::on` for layer membership (handling through/blind vias and wildcard layers like
/// `F&B.Cu` / `*.Cu`) and rounded integer nanometres for exact width/diameter matching.
pub(super) fn match_board_items(items: &[BoardItemRow], filter: &FindFilter) -> Vec<u64> {
    let net_pat = filter.net_glob.trim().to_lowercase();
    let ref_pat = filter.ref_glob.trim().to_lowercase();
    let val_pat = filter.val_glob.trim().to_lowercase();
    let mut out = Vec::new();
    for item in items {
        let l = &item.line;
        if !class_matches_type(l.class, &filter.item_type) {
            continue;
        }
        if !filter.layer.is_empty() && filter.layer != ANY && !l.on(&filter.layer) {
            continue;
        }
        if !net_pat.is_empty() {
            let shown = crate::engine::net_shown(&l.net).to_lowercase();
            let raw = l.net.to_lowercase();
            if !glob(&net_pat, &shown) && !glob(&net_pat, &raw) {
                continue;
            }
        }
        if let Some(want_nm) = filter.size_nm {
            if (l.class != Class::Track && !l.class.via()) || mm_to_nm(l.size) != want_nm {
                continue;
            }
        }
        if !ref_pat.is_empty() {
            if l.class != Class::Footprint || !glob(&ref_pat, &item.reference.to_lowercase()) {
                continue;
            }
        }
        if !val_pat.is_empty() {
            if l.class != Class::Footprint || !glob(&val_pat, &item.value.to_lowercase()) {
                continue;
            }
        }
        if let Some(want_locked) = filter.locked
            && l.locked != want_locked
        {
            continue;
        }
        out.push(l.id);
    }
    out
}

/// Extract `(Reference, Value)` by lowercase footprint UUID from a parsed `.kicad_pcb` tree,
/// honoring active design variant `(field (name "Value") (value "..."))` overrides
/// (`dialog_find_by_properties.cpp:196-217`).
fn footprint_props_by_uuid(
    tree: &Sexpr,
    active_variant: Option<&str>,
) -> HashMap<String, (String, String)> {
    let active_variant = active_variant.filter(|v| !v.is_empty());
    let mut out = HashMap::new();
    for fp in tree.all("footprint") {
        let Some(u) = fp
            .get("uuid")
            .map(|n| n.arg(0).to_ascii_lowercase())
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        let mut reference = String::new();
        let mut value = String::new();
        for p in fp.all("property") {
            match p.arg(0).as_str() {
                "Reference" => reference = p.arg(1),
                "Value" => value = p.arg(1),
                _ => {}
            }
        }
        if reference.is_empty() || value.is_empty() {
            for t in fp.all("fp_text") {
                match t.arg(0).as_str() {
                    "reference" if reference.is_empty() => reference = t.arg(1),
                    "value" if value.is_empty() => value = t.arg(1),
                    _ => {}
                }
            }
        }
        if let Some(vname) = active_variant {
            for v in fp.all("variant") {
                let name = v
                    .get("name")
                    .map(|n| n.arg(0))
                    .unwrap_or_else(|| v.arg(0));
                if !crate::engine::same_variant_name(&name, vname) {
                    continue;
                }
                for f in v.all("field") {
                    if f.get("name").is_some_and(|n| n.arg(0) == "Value")
                        && let Some(val) = f.get("value")
                    {
                        value = val.arg(0);
                    }
                }
            }
        }
        out.insert(u, (reference, value));
    }
    out
}

#[derive(Clone, Debug, Default)]
pub(super) struct FindByPropertiesForm {
    pub mark: Option<crate::engine::Mark>,
    pub active_variant: Option<String>,
    pub items: Vec<BoardItemRow>,
}

/// Confirm that the board's active design variant has not changed (nor failed to read) between
/// dialog open and Apply, since `SetCurrentVariant` only mutates `meta.current_variant` without
/// changing `doc.mark()`.
pub(super) fn check_variant_unchanged(
    opened: Option<&str>,
    live: Result<Option<String>, String>,
) -> Result<(), String> {
    let live = live?;
    fn norm(v: Option<&str>) -> Option<&str> {
        v.filter(|s| !s.is_empty())
    }
    if norm(live.as_deref()) != norm(opened) {
        return Err(
            "The active design variant changed while Find by Properties was open. Close and reopen it."
                .into(),
        );
    }
    Ok(())
}

impl Form {
    pub(super) fn lay_out_find_by_properties(
        &mut self,
        data: FindByPropertiesForm,
        layers: &[String],
    ) {
        self.fields.push(Field::new(
            TYPE_FIELD,
            Value::One(TYPES.iter().map(|s| (*s).to_owned()).collect(), 0),
        ));
        let mut layer_opts = vec![ANY.to_owned()];
        layer_opts.extend(layers.iter().cloned());
        self.fields
            .push(Field::new(LAYER_FIELD, Value::One(layer_opts, 0)));
        self.text(NET_FIELD, "");
        self.text(size_field_label(self.unit), "");
        self.text(REF_FIELD, "");
        self.text(VAL_FIELD, "");
        self.fields.push(Field::new(
            LOCK_FIELD,
            Value::One(LOCK_CHOICES.iter().map(|s| (*s).to_owned()).collect(), 0),
        ));
        self.tick(DESELECT_FIELD, true);
        self.tick(ZOOM_FIELD, false);
        self.find_by_props = data;
        self.active = 0;
    }

    fn find_by_props_filter(&self) -> Result<FindFilter, String> {
        let pick = |idx: usize| -> String {
            match self.fields.get(idx).map(|f| &f.value) {
                Some(Value::One(all, i)) => all.get(*i).cloned().unwrap_or_default(),
                _ => String::new(),
            }
        };
        let text = |idx: usize| -> String {
            match self.fields.get(idx).map(|f| &f.value) {
                Some(Value::Text(tb)) => tb.text.clone(),
                _ => String::new(),
            }
        };
        let item_type = pick(0);
        let layer = pick(1);
        let net_glob = text(2);
        let size_nm = parse_optional_length_nm(&text(3), self.unit)?;
        let ref_glob = text(4);
        let val_glob = text(5);
        let locked = match pick(6).as_str() {
            "Locked only" => Some(true),
            "Unlocked only" => Some(false),
            _ => None,
        };
        Ok(FindFilter {
            item_type,
            layer,
            net_glob,
            size_nm,
            ref_glob,
            val_glob,
            locked,
        })
    }

    fn find_by_props_deselect(&self) -> bool {
        matches!(self.fields.get(7).map(|f| &f.value), Some(Value::Tick(true)))
    }

    fn find_by_props_zoom(&self) -> bool {
        matches!(self.fields.get(8).map(|f| &f.value), Some(Value::Tick(true)))
    }

    pub(super) fn find_by_props_said(&self) -> Result<String, String> {
        let filter = self.find_by_props_filter()?;
        let ids = match_board_items(&self.find_by_props.items, &filter);
        if ids.is_empty() {
            Ok("0 items match".into())
        } else {
            Ok(format!("{} match", counted(ids.len(), "item")))
        }
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_find_by_properties(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Find by Properties is only available on boards.".into());
        }
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let _turn = sheet.doc.turn()?;
        let active_variant = crate::engine::agents::current_variant(sheet.doc.handle(), 3)?;
        let lines: Vec<Line> = sheet.doc.lines()?;
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let fp_props = footprint_props_by_uuid(&tree, active_variant.as_deref());

        let mut items = Vec::with_capacity(lines.len());
        for line in lines {
            let (reference, value) = if line.class == Class::Footprint {
                sheet
                    .doc
                    .uuid(line.id)
                    .ok()
                    .and_then(|u| fp_props.get(&u.to_ascii_lowercase()).cloned())
                    .unwrap_or_default()
            } else {
                (String::new(), String::new())
            };
            items.push(BoardItemRow {
                line,
                reference,
                value,
            });
        }

        // Offer the board's actual layers (copper front-to-back, then non-copper) so `In1.Cu`
        // matches through/blind vias and `B.Cu` matches `F&B.Cu` zones via `Line::on`.
        let mut board_layers: Vec<_> = sheet.layers.iter().collect();
        board_layers.sort_by_key(|l| (!l.copper, l.copper && l.name == BACK, l.copper && l.name != FRONT));
        let layers: Vec<String> = board_layers.into_iter().map(|l| l.name.clone()).collect();

        let mark = Some(sheet.doc.mark());
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();

        let mut form = Form::new(Kind::FindByProperties, doc_path, revision);
        form.unit = self.ui.status_bar.unit();
        form.lay_out_find_by_properties(
            FindByPropertiesForm {
                mark,
                active_variant,
                items,
            },
            &layers,
        );
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_find_by_properties(&mut self) -> Result<(), String> {
        let Some(form) = &self.bulk else { return Ok(()) };
        let filter = form.find_by_props_filter()?;
        let deselect = form.find_by_props_deselect();
        let zoom = form.find_by_props_zoom();
        let data = form.find_by_props.clone();
        let path = form.path.clone();

        let sheet = self.board()?.0;
        if sheet.doc.path() != path {
            return Err("Another board is open now. Close this and open it again.".into());
        }
        // Acquire `doc.turn()?` before checking `doc.mark()` and hold it through selection so an
        // external agent edit refreshes `engine.revision()` and is caught before selecting stale IDs.
        let _turn = sheet.doc.turn()?;
        if data.mark.is_some_and(|m| sheet.doc.mark() != m) {
            return Err(
                "The board changed while Find by Properties was open. Close and reopen it.".into(),
            );
        }
        check_variant_unchanged(
            data.active_variant.as_deref(),
            crate::engine::agents::current_variant(sheet.doc.handle(), 3),
        )?;

        let matched = match_board_items(&data.items, &filter);
        if deselect {
            sheet.tools.selection.clear();
        }
        for &id in &matched {
            sheet.tools.selection.insert(id);
        }
        if zoom && !matched.is_empty() {
            let sel: Vec<u64> = sheet.tools.selection.iter().copied().collect();
            if let Some(bounds) = sheet.scene.bounds_of(&sel) {
                sheet.view.fit(bounds);
            }
        }
        self.message = Some(format!(
            "Find by Properties: {} matched",
            counted(matched.len(), "item")
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    fn make_line(
        id: u64,
        class: Class,
        layers: &[&str],
        net: &str,
        size: f64,
        locked: bool,
    ) -> Line {
        Line {
            id,
            class,
            layers: layers.iter().map(|s| (*s).to_owned()).collect(),
            net: net.to_owned(),
            size,
            drill: 0.0,
            locked,
            name: String::new(),
            pts: vec![],
            rings: vec![],
        }
    }

    #[test]
    fn filters_by_line_on_exact_nm_and_properties() {
        let items = vec![
            BoardItemRow {
                line: make_line(1, Class::Track, &["F.Cu"], "GND", 0.2, false),
                reference: String::new(),
                value: String::new(),
            },
            BoardItemRow {
                line: make_line(2, Class::Track, &["F.Cu"], "GND", 0.200001, false),
                reference: String::new(),
                value: String::new(),
            },
            BoardItemRow {
                line: make_line(3, Class::Through, &["F.Cu", "B.Cu"], "GND", 0.8, false),
                reference: String::new(),
                value: String::new(),
            },
            BoardItemRow {
                line: make_line(4, Class::Blind, &["F.Cu", "In2.Cu"], "GND", 0.5, false),
                reference: String::new(),
                value: String::new(),
            },
            BoardItemRow {
                line: make_line(5, Class::Zone, &["F&B.Cu"], "GND", 0.0, false),
                reference: String::new(),
                value: String::new(),
            },
            BoardItemRow {
                line: make_line(6, Class::Footprint, &["F.Cu"], "", 0.0, true),
                reference: "R12".into(),
                value: "10k".into(),
            },
        ];

        // Exact rounded nm: 0.2 mm matches 0.2 (id 1) and does NOT match 0.200001 (id 2).
        let f_nm = FindFilter {
            item_type: "Tracks".into(),
            layer: "F.Cu".into(),
            net_glob: "gnd".into(),
            size_nm: Some(200_000),
            ..Default::default()
        };
        assert_eq!(match_board_items(&items, &f_nm), vec![1]);

        // `Line::on("In1.Cu")` matches through via (3) and F.Cu-In2.Cu blind via (4)!
        let f_in1 = FindFilter {
            item_type: "Vias".into(),
            layer: "In1.Cu".into(),
            ..Default::default()
        };
        assert_eq!(match_board_items(&items, &f_in1), vec![3, 4]);

        // `Line::on("B.Cu")` matches `F&B.Cu` zone (5)!
        let f_bcu = FindFilter {
            item_type: "Zones".into(),
            layer: "B.Cu".into(),
            ..Default::default()
        };
        assert_eq!(match_board_items(&items, &f_bcu), vec![5]);

        // Footprint reference + value + locked.
        let f_fp = FindFilter {
            ref_glob: "R*".into(),
            val_glob: "10*".into(),
            locked: Some(true),
            ..Default::default()
        };
        assert_eq!(match_board_items(&items, &f_fp), vec![6]);

        // Invalid sizes rejected.
        assert!(parse_optional_mm_nm("-0.1").is_err());
        assert!(parse_optional_mm_nm("0").is_err());
        assert!(parse_optional_mm_nm("abc").is_err());
        assert_eq!(parse_optional_mm_nm(" 0.2 ").unwrap(), Some(200_000));
    }

    #[test]
    fn footprint_props_honors_active_variant_value_override() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (footprint "R_0603" (uuid "11111111-0000-0000-0000-000000000001")
                    (property "Reference" "R1")
                    (property "Value" "10k")
                    (variant (name "Prod") (field (name "Value") (value "20k")))))"#,
        )
        .unwrap();
        let base = footprint_props_by_uuid(&board, None);
        assert_eq!(
            base["11111111-0000-0000-0000-000000000001"],
            ("R1".into(), "10k".into())
        );
        let prod = footprint_props_by_uuid(&board, Some("Prod"));
        assert_eq!(
            prod["11111111-0000-0000-0000-000000000001"],
            ("R1".into(), "20k".into())
        );
    }

    #[test]
    fn check_variant_unchanged_rejects_variant_change_or_ipc_error() {
        assert!(check_variant_unchanged(Some("V"), Ok(Some("V".into()))).is_ok());
        assert!(check_variant_unchanged(None, Ok(None)).is_ok());
        assert!(check_variant_unchanged(None, Ok(Some(String::new()))).is_ok());
        assert!(check_variant_unchanged(Some("V"), Ok(None)).is_err());
        assert!(check_variant_unchanged(None, Ok(Some("V".into()))).is_err());
        assert!(check_variant_unchanged(Some("V1"), Ok(Some("V2".into()))).is_err());
        assert!(check_variant_unchanged(Some("V"), Err("ipc failed".into())).is_err());
    }

    #[test]
    fn find_by_properties_width_honors_mm_mil_and_in() {
        assert_eq!(parse_optional_length_nm("", LengthUnit::Mil).unwrap(), None);
        assert_eq!(
            parse_optional_length_nm("10", LengthUnit::Mil).unwrap(),
            Some(254_000)
        );
        assert_eq!(
            parse_optional_length_nm("0.01", LengthUnit::In).unwrap(),
            Some(254_000)
        );
        assert_eq!(
            parse_optional_length_nm("0.254", LengthUnit::Mm).unwrap(),
            Some(254_000)
        );
        assert_eq!(
            parse_optional_length_nm("0.1mm + 4mil", LengthUnit::In).unwrap(),
            Some(201_600)
        );
        // Displayed upper bound is accepted in every unit; 1 nm above is rejected.
        for unit in [LengthUnit::Mm, LengthUnit::Mil, LengthUnit::In] {
            let max_shown = tool_options::shown(MAX_SIZE_MM, unit);
            assert_eq!(
                parse_optional_length_nm(&max_shown, unit).unwrap(),
                Some(MAX_SIZE_NM),
                "displayed max {max_shown} in {unit:?}"
            );
            assert!(parse_optional_length_nm("2147.000001mm", unit).is_err());
            assert!(parse_optional_length_nm("-1", unit).is_err());
            assert!(parse_optional_length_nm("0", unit).is_err());
        }

        // Form label reflects active unit and matches a 10 mil (0.254 mm) track.
        let mut form = Form::new(Kind::FindByProperties, PathBuf::from("b.kicad_pcb"), 1);
        form.unit = LengthUnit::Mil;
        form.lay_out_find_by_properties(
            FindByPropertiesForm {
                mark: None,
                active_variant: None,
                items: vec![BoardItemRow {
                    line: make_line(1, Class::Track, &["F.Cu"], "GND", 0.254, false),
                    reference: String::new(),
                    value: String::new(),
                }],
            },
            &["F.Cu".into()],
        );
        assert_eq!(form.fields[3].name, "Width / Diameter (mil)");
        if let Value::Text(tb) = &mut form.fields[3].value {
            tb.text = "10".into();
        }
        assert_eq!(form.find_by_props_said().unwrap(), "1 item match");
    }
}
