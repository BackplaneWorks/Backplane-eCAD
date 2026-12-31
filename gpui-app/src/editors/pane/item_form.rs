//! Edit the selected items in one form. Board rows update as their dependencies change.
//! Schematic fields are validated together when the user applies them.
use super::*;
use super::pad::NET;
use crate::editors::stitching::Area;

/// More than this would be slow to try at every key.
const MOST: usize = 200;
type Row = (String, String);

#[derive(Default)]
pub(super) struct Own {
    ids: Vec<u64>,
    schematic: bool,
    /// "Via", "Footprint R1" or "3 items".
    pub(super) name: String,
    /// As the items are now.
    base: Vec<Row>,
    /// As the rows were last filled in, to tell what was typed since.
    shown: HashMap<String, String>,
    /// What is to change, in the order of the rows.
    given: Vec<Row>,
    lists: HashMap<String, Vec<String>>,
    /// What lengths are shown in, and what a bare number is read in. `base` is in mm.
    unit: crate::engine::LengthUnit,
    /// The rows that are lengths.
    lengths: std::collections::HashSet<String>,
    /// Of each item, for the rows it has after a change.
    sorts: Vec<several::Sort>,
    fault: Option<String>,
    /// A stitching area that is not on the board yet, as it was drawn and as the rows have it now.
    pub(super) draft: Option<[Area; 2]>,
}

fn find<'a>(rows: &'a [Row], key: &str) -> Option<&'a str> {
    rows.iter().find(|r| r.0 == key).map(|r| r.1.as_str())
}
fn text_of(value: &Value) -> Option<&str> {
    match value {
        Value::Head => None,
        Value::Tick(on) => Some(if *on { "yes" } else { "no" }),
        Value::One(all, at) => all.get(*at).map(String::as_str),
        Value::Text(text) => Some(&text.text),
    }
}
/// The fields that a symbol does not have but is offered, empty, after those it has.
fn offer(fields: &mut Vec<(String, String, bool)>, custom: &mut Vec<String>, templates: &[(String, bool)]) {
    let mut at = fields.iter().rposition(|f| custom.contains(&f.0)).map_or(fields.len(), |i| i + 1);
    for (name, _) in templates {
        if !fields.iter().any(|f| f.0 == *name) {
            fields.insert(at, (name.clone(), String::new(), true));
            custom.push(name.clone());
            at += 1;
        }
    }
}
/// The same changes in the orders that they may be possible in: a via never has a drill wider than itself.
fn orders(changes: &[Row]) -> Vec<Vec<Row>> {
    let mut all = vec![changes.to_vec()];
    let drill = changes.iter().position(|c| c.0 == "Drill");
    if let (Some(d), Some(s)) = (drill, changes.iter().position(|c| c.0 == "Size")) {
        let mut other = changes.to_vec();
        other.swap(d, s);
        all.push(other);
    }
    all
}

impl Own {
    /// A row as it is shown.
    fn said(&self, key: &str, now: &str) -> String {
        if !self.lengths.contains(key) || now == several::DIFFERENT || now.is_empty() {
            return now.to_owned();
        }
        several::held(key, now.to_owned(), true).display(self.unit)
    }
    /// What was typed, with lengths in mm.
    fn meant(&self, key: &str, typed: &str) -> Result<String, String> {
        several::parse_property_value(key, typed, self.lengths.contains(key), self.unit)
    }
    /// Whether what was typed says the same as `now`, which has its lengths in mm.
    fn same(&self, key: &str, typed: &str, now: &str) -> bool {
        if !self.lengths.contains(key) || now == several::DIFFERENT {
            return typed == now;
        }
        self.meant(key, typed).is_ok_and(|mm| several::parse_property_value(key, now, true, crate::engine::LengthUnit::Mm) == Ok(mm))
    }
    /// Whether what was typed is what the items have.
    fn is_base(&self, key: &str, typed: &str) -> bool {
        find(&self.base, key).is_some_and(|base| self.same(key, typed, base))
    }
    /// The changes without those to an old value that the row would have anyway. `rows` tells how the rows
    /// are with some changes, in mm.
    fn needed(&self, mut given: Vec<Row>, mut rows: impl FnMut(&[Row]) -> Option<Vec<Row>>) -> Vec<Row> {
        for (key, _) in given.clone().iter().filter(|(key, now)| self.is_base(key, now)) {
            let rest: Vec<Row> = given.iter().filter(|g| g.0 != *key).cloned().collect();
            if rest.is_empty() || rows(&rest).is_some_and(|rows| find(&rows, key) == find(&self.base, key)) {
                given = rest;
            }
        }
        given
    }
    /// The changes as the document is asked for them: lengths in mm, and a net that the board does not have yet as a new one.
    fn asked(&self, changes: &[Row]) -> Result<Vec<Row>, String> {
        let known = |net: &String| net.is_empty() || self.lists.get(NET).is_none_or(|l| l.contains(net)) || find(&self.base, NET) == Some(net);
        changes.iter().map(|(key, value)| {
            let new = !self.schematic && key == NET && !known(value);
            Ok((if new { crate::engine::NEW_NET.to_owned() } else { key.clone() }, self.meant(key, value)?))
        }).collect()
    }
}

impl Form {
    pub(super) fn takes_new_net(&self) -> bool {
        self.kind == Kind::Own && !self.own.schematic && self.own.draft.is_none()
    }
    pub(super) fn lay_out_own(&mut self, rows: &[Row]) {
        if self.fields.is_empty() {
            let name = self.own.name.clone();
            self.head(&name);
        }
        let active = self.fields.get(self.active).filter(|f| !matches!(f.value, Value::Head)).map(|f| f.name.clone());
        let mut old: Vec<Field> = self.fields.drain(1..).collect();
        // The texts of a part can say "yes" and mean no answer.
        let texts = rows.iter().position(|r| r.0 == "Reference").unwrap_or(rows.len());
        let mut shown = HashMap::new();
        for (i, (key, now)) in rows.iter().enumerate() {
            let value = find(&self.own.given, key).map_or_else(|| self.own.said(key, now), str::to_owned);
            // A line someone types in stays as it is, with its caret, also while it says the same in other words:
            // `0.2` on the way from `0.2 mm` to `0.25`.
            let stays = |text: &str| text == value || find(&self.own.given, key).is_none() && self.own.same(key, text, now);
            if let Some(at) = old.iter().position(|f| f.name == *key && matches!(f.value, Value::Text(_)) && text_of(&f.value).is_some_and(stays)) {
                self.fields.push(old.swap_remove(at));
            } else {
                let list = self.own.lists.get(key).filter(|l| !l.is_empty());
                let flag = match list {
                    Some(l) => (self.own.schematic || i < texts) && l.iter().all(|c| c == "yes" || c == "no"),
                    None => !self.own.schematic && i < texts,
                };
                let answer = matches!(find(&self.own.base, key).unwrap_or(now), "yes" | "no");
                let made = match list {
                    _ if flag && answer => Value::Tick(value == "yes"),
                    Some(list) => {
                        let mut all = list.clone();
                        let at = all.iter().position(|c| *c == value).unwrap_or_else(|| {
                            all.insert(0, value.clone());
                            0
                        });
                        Value::One(all, at)
                    }
                    None => Value::Text(TextBox::line(value.clone())),
                };
                self.fields.push(Field::new(key.clone(), made));
            }
            shown.insert(key.clone(), value);
        }
        self.own.shown = shown;
        self.active = active.and_then(|name| self.fields.iter().position(|f| f.name == name)).unwrap_or_else(|| {
            let first = |is: fn(&Value) -> bool| self.fields.iter().position(|f| is(&f.value));
            first(|v| matches!(v, Value::Text(_))).or_else(|| first(|v| !matches!(v, Value::Head))).unwrap_or(0)
        });
    }
    /// What is to change now, or nothing when that is as before. On a board a row that is back at its
    /// old value is among them while others change, as those may move it: see `Own::needed`.
    fn newly_given(&self) -> Option<Vec<Row>> {
        let mut given = vec![];
        for f in &self.fields {
            let Some(now) = text_of(&f.value) else { continue };
            let typed = self.own.shown.get(&f.name).is_some_and(|s| s != now) || find(&self.own.given, &f.name).is_some();
            if typed && !(self.own.schematic && self.own.is_base(&f.name, now)) {
                given.push((f.name.clone(), now.to_owned()));
            }
        }
        if given.iter().all(|(key, now)| self.own.is_base(key, now)) {
            given.clear();
        }
        (given != self.own.given).then_some(given)
    }
    pub(super) fn own_edit(&self) -> Result<(Edit, String), String> {
        let own = &self.own;
        if let Some(e) = &own.fault {
            return Err(e.clone());
        }
        if let Some([_, area]) = &own.draft {
            if area.net.is_empty() {
                return Err("Choose the net of the vias".into());
            }
            if area.guard && area.guarded.is_empty() {
                return Err("Choose the net that the vias go along".into());
            }
            return Ok((Edit::Stitching { area: area.clone(), was: None, ids: vec![] }, format!("Adds stitching vias of {}", crate::engine::net_shown(&area.net))));
        }
        if own.given.is_empty() {
            return Err("Nothing is changed yet".into());
        }
        let asked = own.asked(&own.given)?;
        if own.schematic {
            if let ([id], [(key, value)]) = (own.ids.as_slice(), asked.as_slice()) {
                return Ok((Edit::SetProperty { id: *id, key: key.clone(), value: value.clone() }, format!("Changes {key}")));
            }
        }
        let changes = own.ids.iter().flat_map(|&id| asked.iter().map(move |(k, v)| (id, k.clone(), v.clone()))).collect();
        let names: Vec<&str> = own.given.iter().map(|g| g.0.as_str()).collect();
        let whom = if own.ids.len() > 1 { format!(" of {}", own.name) } else { String::new() };
        Ok((Edit::SetProperties { changes }, format!("Changes {}{whom}", names.join(", "))))
    }
}

impl KicadBloodPane {
    /// The form for a stitching area whose outline was drawn. It is not on the board before that is applied.
    pub(in super::super) fn open_drafted(&mut self, area: Area) -> Result<(), String> {
        let unit = self.ui.status_bar.unit();
        let sheet = self.sheet()?;
        let (area, rows) = sheet.doc.drafted(&area, &[])?;
        let sorts = vec![several::Sort { kind: "via stitching".into(), custom: vec![] }];
        let fields = several::common_of([Ok((rows, sorts[0].clone()))].into_iter())?;
        let lengths = fields.iter().filter(|f| f.3).map(|f| f.0.clone()).collect();
        let base: Vec<Row> = fields.into_iter().filter(|f| f.2).map(|f| (f.0, f.1)).collect();
        let mut form = Form::new(Kind::Own, sheet.doc.path().to_owned(), sheet.doc.revision());
        form.own = Own { name: "Via stitching".into(), base: base.clone(), unit, lengths, sorts, draft: Some([area.clone(), area]), ..Own::default() };
        self.lists_for(&mut form.own, &base);
        form.lay_out_own(&base);
        self.bulk = Some(form);
        Ok(())
    }
    /// The rows that Properties has for what is selected, and closed again.
    #[cfg(test)]
    pub(in super::super) fn own_rows(&mut self) -> Vec<(String, String)> {
        self.open_own().unwrap();
        let form = self.bulk.take().unwrap();
        form.fields.iter().map(|f| (f.name.clone(), text_of(&f.value).unwrap_or_default().to_owned())).collect()
    }
    pub(super) fn open_own(&mut self) -> Result<(), String> {
        let schematic = self.mode() == EditorMode::Schematic;
        let unit = self.ui.status_bar.unit();
        let sheet = self.sheet()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the drawing first".into());
        }
        if sheet.tools.selection.is_empty() {
            let at = sheet.view.cursor.ok_or("Nothing is selected")?;
            let reach = 1. / sheet.view.px_per_mm();
            let id = sheet.doc.hit_seen(at, 5. * reach, &sheet.scene)?.ok_or("Nothing is selected")?;
            // A pad is smaller than its part or the tracks that end on it, so it is what was meant.
            let layer = sheet.tools.layer.clone();
            if crate::engine::is_pad(id) {
                sheet.tools.selection = [id].into();
                return self.open_pad();
            }
            if !schematic && matches!(sheet.doc.kind(id)?.0.as_str(), "footprint" | "track") && sheet.doc.pad_at(at, 0., &layer)?.is_some() {
                return self.open_pad();
            }
            sheet.tools.selection = [id].into();
        }
        if sheet.tools.selection.len() == 1 && sheet.tools.selection.first().is_some_and(|id| crate::engine::is_pad(*id)) {
            return self.open_pad();
        }
        let ids: Vec<u64> = sheet.tools.selection.iter().copied().collect();
        if ids.len() > MOST && schematic {
            return Err(format!("Select at most {MOST} items, or use Edit Text & Graphics"));
        }
        if ids.len() > MOST {
            return Err(format!("Select at most {MOST} items, or change them with Edit Tracks & Vias or Edit Text & Graphics"));
        }
        let templates = if schematic { sheet.doc.field_templates() } else { vec![] };
        let mut sorts = vec![];
        let mut each = vec![];
        for &id in &ids {
            let mut fields = sheet.doc.properties_now(id, false)?;
            let kind = fields.iter().find(|f| f.0 == "Kind").map_or(String::new(), |f| f.1.clone());
            let mut custom = sheet.doc.custom_property_names(id);
            if schematic && kind == "symbol" {
                offer(&mut fields, &mut custom, &templates);
            }
            sorts.push(several::Sort { kind, custom });
            each.push(fields);
        }
        let fields = several::common_of(each.into_iter().zip(sorts.iter().cloned()).map(Ok))?;
        let of = |key: &str| fields.iter().find(|f| f.0 == key).map(|f| f.1.clone()).unwrap_or_default();
        let kind = of("Kind");
        let mut name = kind.clone();
        if let Some(first) = name.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        let name = match ids.len() {
            1 if !of("Reference").is_empty() => format!("{name} {}", of("Reference")),
            1 => name,
            n => counted(n, "item"),
        };
        let lengths = fields.iter().filter(|f| f.3).map(|f| f.0.clone()).collect();
        let mut base: Vec<Row> = fields.into_iter().filter(|f| f.2).map(|f| (f.0, f.1)).collect();
        if schematic {
            base.sort_by_key(|(key, _)| matches!(key.as_str(), "X" | "Y" | "Angle"));
        }
        if base.is_empty() {
            return Err("This item has nothing to edit".into());
        }
        let mut form = Form::new(Kind::Own, sheet.doc.path().to_owned(), sheet.doc.revision());
        form.own = Own { ids, name, schematic, base: base.clone(), unit, lengths, sorts, ..Own::default() };
        if matches!(kind.as_str(), "track" | "arc" | "zone") {
            form.own.lists.insert("Layer".into(), sheet.copper());
        }
        self.lists_for(&mut form.own, &base);
        form.lay_out_own(&base);
        self.bulk = Some(form);
        Ok(())
    }
    fn lists_for(&mut self, own: &mut Own, rows: &[Row]) {
        for (key, now) in rows {
            if !own.lists.contains_key(key) {
                let list = if own.schematic {
                    self.sheet().map(|s| s.doc.sheet_choices(own.ids[0], key, now)).unwrap_or_default()
                } else {
                    self.choices(key)
                };
                own.lists.insert(key.clone(), list);
            }
        }
    }
    /// The rows after what was typed.
    pub(super) fn settle_own(&mut self) {
        let Some(mut form) = self.bulk.take_if(|f| f.kind == Kind::Own) else { return };
        if let Some(given) = form.newly_given() {
            if form.own.schematic {
                form.own.given = given;
                self.bulk = Some(form);
                return;
            }
            match self.tried(&form.own, given) {
                Ok((rows, lengths, given)) => {
                    form.own.lengths.extend(lengths);
                    self.lists_for(&mut form.own, &rows);
                    form.own.fault = None;
                    form.own.given = given;
                    let asked = form.own.asked(&form.own.given);
                    if let Some([drawn, now]) = form.own.draft.as_mut() {
                        match asked.and_then(|a| self.sheet()?.doc.drafted(drawn, &a)) {
                            Ok((area, _)) => *now = area,
                            Err(e) => form.own.fault = Some(e),
                        }
                    }
                    form.lay_out_own(&rows);
                }
                Err((e, given)) => {
                    form.own.fault = Some(e);
                    form.own.given = given;
                }
            }
        }
        self.bulk = Some(form);
    }
    /// The rows that the items would have with these changes, which are lengths, and the changes in an order that works.
    fn tried(&mut self, own: &Own, given: Vec<Row>) -> Result<(Vec<Row>, Vec<String>, Vec<Row>), (String, Vec<Row>)> {
        let sheet = match self.sheet() {
            Ok(sheet) => sheet,
            Err(e) => return Err((e, given)),
        };
        let mut attempt = |given: &[Row]| -> Result<(Vec<Row>, Vec<String>, Vec<Row>), String> {
            let mut first = None;
            for order in orders(given) {
                let asked = own.asked(&order)?;
                let all = match &own.draft {
                    Some([drawn, _]) => sheet.doc.drafted(drawn, &asked).map(|d| vec![d.1]),
                    None => own.ids.iter().map(|&id| sheet.doc.tried(id, &asked)).collect::<Result<Vec<_>, _>>(),
                };
                match all {
                    Ok(all) => {
                        let rows = several::common_of(all.into_iter().zip(own.sorts.iter().cloned()).map(Ok))?;
                        let lengths = rows.iter().filter(|f| f.3).map(|f| f.0.clone()).collect();
                        return Ok((rows.into_iter().filter(|f| f.2).map(|f| (f.0, f.1)).collect(), lengths, order));
                    }
                    Err(e) => first = first.or(Some(e)),
                }
            }
            Err(first.unwrap_or_default())
        };
        let given = own.needed(given, |rest| attempt(rest).ok().map(|found| found.0));
        // What was typed in a row that another choice takes away goes with it.
        let here = |rows: &[Row], given: &[Row]| given.iter().all(|g| rows.iter().any(|r| r.0 == g.0));
        let error = match attempt(&given) {
            Ok((rows, lengths, order)) if here(&rows, &order) => return Ok((rows, lengths, order)),
            Ok(_) => None,
            Err(e) => Some(e),
        };
        let lasting: Vec<Row> = given.iter().filter(|g| find(&own.base, &g.0).is_some()).cloned().collect();
        if let Ok((rows, ..)) = attempt(&lasting) {
            let left: Vec<Row> = given.iter().filter(|g| rows.iter().any(|r| r.0 == g.0)).cloned().collect();
            if left.len() < given.len() {
                if let Ok(found) = attempt(&left) {
                    return Ok(found);
                }
            }
        }
        Err((error.unwrap_or_else(|| "These do not go together".into()), given))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{blank, set};
    use super::*;
    use core::prelude::v1::test;

    fn rows(all: &[(&str, &str)]) -> Vec<Row> {
        all.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }
    fn form() -> Form {
        let base = rows(&[("Layer", "F.Cu"), ("Size", "0.6"), ("Locked", "no"), ("Reference", "R1"), ("Value", "yes")]);
        let mut f = blank(Kind::Own);
        f.own = Own { ids: vec![7, 8], name: "2 items".into(), base: base.clone(), ..Own::default() };
        f.own.lists.insert("Layer".into(), vec!["F.Cu".into(), "B.Cu".into()]);
        f.lay_out_own(&base);
        f
    }

    #[test]
    fn rows_are_made_for_what_they_hold() {
        let f = form();
        let sorts: Vec<&str> = f.fields.iter().map(|f| match f.value {
            Value::Head => "head",
            Value::Tick(_) => "tick",
            Value::One(..) => "list",
            Value::Text(_) => "text",
        }).collect();
        assert_eq!(sorts, ["head", "list", "text", "tick", "text", "text"]);
        assert_eq!(f.fields[f.active].name, "Size");
        assert_eq!(f.own_edit().unwrap_err(), "Nothing is changed yet");
        assert!(f.newly_given().is_none());
    }

    #[test]
    fn only_what_was_typed_changes() {
        let mut f = form();
        set(&mut f, "Size", "0.80");
        set(&mut f, "Locked", "yes");
        f.own.given = f.newly_given().unwrap();
        assert_eq!(f.own.given, rows(&[("Size", "0.80"), ("Locked", "yes")]));
        // The engine says it in its own way, and has one more row now. What was typed stays.
        f.lay_out_own(&rows(&[("Layer", "F.Cu"), ("Size", "0.8"), ("Inner", "0.5"), ("Locked", "yes"), ("Reference", "R1"), ("Value", "yes")]));
        assert!(f.newly_given().is_none());
        assert_eq!(f.typed("Size").unwrap(), "0.80");
        let (edit, what) = f.own_edit().unwrap();
        let Edit::SetProperties { changes } = edit else { panic!() };
        assert_eq!(changes.len(), 4);
        assert_eq!((changes[0].0, changes[3].0, what.as_str()), (7, 8, "Changes Size, Locked of 2 items"));
        // Back to how it was is no change, as nothing else moves it.
        set(&mut f, "Size", "0.6");
        let given = f.newly_given().unwrap();
        assert_eq!(f.own.needed(given, |_| Some(f.own.base.clone())), rows(&[("Locked", "yes")]));
    }

    #[test]
    fn a_net_that_is_not_there_is_asked_for_as_a_new_one() {
        let base = rows(&[("Layer", "F.Cu"), ("Net", "GND"), ("Width", "0.2")]);
        let mut f = blank(Kind::Own);
        f.own = Own { ids: vec![7, 8], name: "2 items".into(), base: base.clone(), ..Own::default() };
        f.own.lists.insert("Net".into(), vec!["GND".into(), "VCC".into()]);
        f.lay_out_own(&base);
        for (to, key) in [("VCC", "Net"), ("VBAT", crate::engine::NEW_NET)] {
            if let Some(Value::One(all, _)) = f.fields.iter_mut().find(|x| x.name == "Net").map(|x| &mut x.value) {
                if !all.iter().any(|n| n == to) { all.push(to.into()); }
            }
            set(&mut f, "Net", to);
            f.own.given = f.newly_given().unwrap();
            assert_eq!(f.own.given, rows(&[("Net", to)]));
            let Edit::SetProperties { changes } = f.own_edit().unwrap().0 else { panic!() };
            assert_eq!(changes, [7, 8].map(|id| (id, key.to_owned(), to.to_owned())));
        }
        // The row keeps its choice when it is laid out again.
        f.lay_out_own(&rows(&[("Layer", "F.Cu"), ("Net", "VBAT"), ("Width", "0.2")]));
        assert_eq!(f.fields.iter().find(|x| x.name == "Net").and_then(|x| text_of(&x.value)), Some("VBAT"));
    }
    #[test]
    fn schematic_fields_and_position_share_an_edit() {
        let mut f = blank(Kind::Own);
        let base = rows(&[("Value", "yes"), ("Do not populate", "no")]);
        f.own = Own { ids: vec![4, 5], schematic: true, base: base.clone(), ..Own::default() };
        f.own.lists.insert("Do not populate".into(), vec!["yes".into(), "no".into()]);
        f.lay_out_own(&base);
        assert!(matches!(f.fields[1].value, Value::Text(_)));
        assert!(matches!(f.fields[2].value, Value::Tick(false)));
        set(&mut f, "Value", "22k");
        set(&mut f, "Do not populate", "yes");
        f.own.given = f.newly_given().unwrap();
        let Edit::SetProperties { changes } = f.own_edit().unwrap().0 else { panic!() };
        assert_eq!(changes.len(), 4);
        assert_eq!(changes[3], (5, "Do not populate".into(), "yes".into()));
        f.own.ids.truncate(1);
        f.own.given.push(("X".into(), "10".into()));
        assert!(matches!(f.own_edit().unwrap().0, Edit::SetProperties { changes } if changes.len() == 3));
        f.own.given = rows(&[("X", "10")]);
        assert!(matches!(f.own_edit().unwrap().0, Edit::SetProperty { id: 4, key, .. } if key == "X"));
    }

    #[test]
    #[ignore = "KICAD_TEST_SHEET=KiCad qa/data/eeschema/issue22854/test.kicad_sch and KICAD_BLOOD_LIB"]
    fn schematic_properties_undo_together() {
        let path = std::path::PathBuf::from(std::env::var_os("KICAD_TEST_SHEET").unwrap());
        let mut doc = crate::engine::Document::open(&path).unwrap();
        let original = doc.text().unwrap();
        let connector = |doc: &mut crate::engine::Document| {
            doc.scene().unwrap().items().iter()
                .find(|item| doc.uuid(item.id).as_deref() == Ok("b3a4452b-7592-4516-a19b-067aabba13d8"))
                .unwrap().id
        };
        let id = connector(&mut doc);
        let base: Vec<Row> = doc.properties(id).unwrap().into_iter().filter(|f| f.2).map(|f| (f.0, f.1)).collect();
        let mut f = blank(Kind::Own);
        f.own = Own { ids: vec![id], schematic: true, base: base.clone(), ..Own::default() };
        for (key, now) in &base {
            f.own.lists.insert(key.clone(), doc.sheet_choices(id, key, now));
        }
        f.lay_out_own(&base);
        set(&mut f, "Value", "Debug port");
        set(&mut f, "Do not populate", "yes");
        f.own.given = f.newly_given().unwrap();
        doc.apply(&f.own_edit().unwrap().0).unwrap();
        let id = connector(&mut doc);
        let after = doc.properties(id).unwrap();
        for (key, value) in [("Value", "Debug port"), ("Do not populate", "yes")] {
            assert!(after.iter().any(|f| f.0 == key && f.1 == value));
        }
        doc.undo().unwrap();
        assert!(doc.text().unwrap() == original);
    }

    #[test]
    fn a_via_shrinks_with_its_drill() {
        let all = orders(&rows(&[("Net", "A"), ("Size", "0.3"), ("Drill", "0.1")]));
        assert_eq!(all[1], rows(&[("Net", "A"), ("Drill", "0.1"), ("Size", "0.3")]));
        assert_eq!(orders(&rows(&[("Size", "0.3")])).len(), 1);
    }

    #[test]
    fn lengths_are_in_the_unit_in_use_and_go_out_in_mm() {
        use crate::engine::LengthUnit::{In, Mil, Mm};
        for (unit, shown, typed, mm) in [(Mil, "393.70079 mil", "10", "0.254"), (In, "0.39370079 in", ".01", "0.254"), (Mm, "10 mm", "0.254", "0.254")] {
            for schematic in [false, true] {
                let base = rows(&[("X", "10"), ("Angle", "10"), ("Value", "10")]);
                let mut f = blank(Kind::Own);
                f.own = Own { ids: vec![7], schematic, base: base.clone(), unit, lengths: ["X".to_owned()].into(), ..Own::default() };
                f.lay_out_own(&base);
                assert_eq!(["X", "Angle", "Value"].map(|k| f.typed(k).unwrap().to_owned()), [shown, "10", "10"]);
                assert!(f.newly_given().is_none());
                // The same length in other words is no change, and the same figure in another unit is one.
                set(&mut f, "X", "10mm");
                assert!(f.newly_given().is_none(), "{unit:?}");
                set(&mut f, "X", typed);
                f.own.given = f.newly_given().unwrap();
                assert_eq!(f.own.given, rows(&[("X", typed)]));
                // What was typed stays as it was typed when the rows come back in mm.
                f.lay_out_own(&rows(&[("X", mm), ("Angle", "10"), ("Value", "10")]));
                assert_eq!(f.typed("X").unwrap(), typed);
                assert!(f.newly_given().is_none());
                let value = match f.own_edit().unwrap().0 {
                    Edit::SetProperty { value, .. } => value,
                    Edit::SetProperties { changes } => changes[0].2.clone(),
                    _ => panic!(),
                };
                assert_eq!(value, mm);
                set(&mut f, "X", "junk");
                f.own.given = f.newly_given().unwrap();
                assert!(f.own_edit().is_err());
            }
        }
    }

    /// A row that means two things is not there, before a change is tried and after.
    #[test]
    fn a_text_named_like_a_length_is_not_joined_with_one() {
        let dir = std::env::temp_dir().join(format!("item-form-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("m.kicad_pcb");
        std::fs::write(&path, r#"(kicad_pcb (version 20260826) (generator "pcbnew") (general (thickness 1.6)) (paper "A4") (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
(footprint "R" (layer "F.Cu") (uuid "33333333-3333-4333-8333-333333333330") (at 15 20) (property "Reference" "R1" (at 0 0) (layer "F.Cu")) (property "Width" "0.2" (at 0 0) (layer "F.Cu")) (pad "1" smd rect (at 0 0) (size 2 2) (layers "F.Cu") (uuid "33333333-3333-4333-8333-333333333331")))
(segment (start 5 10) (end 25 10) (width 0.2) (layer "F.Cu") (net "") (uuid "33333333-3333-4333-8333-333333333332")))"#).unwrap();
        let mut doc = Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let track = doc.hits_seen([20., 10.], 0.1, &scene).unwrap()[0];
        let part = scene.items().iter().map(|i| i.id).find(|&id| doc.kind(id).is_ok_and(|k| k.0 == "footprint")).unwrap();
        for ids in [[track, part], [part, track]] {
            let sorts = ids.map(|id| {
                let kind = doc.properties(id).unwrap().into_iter().find(|f| f.0 == "Kind").unwrap().1;
                several::Sort { kind, custom: doc.custom_property_names(id) }
            });
            let lock = rows(&[("Locked", "yes")]);
            let after: Vec<_> = ids.iter().map(|&id| doc.tried(id, &lock).unwrap()).collect();
            assert!(after.iter().all(|fields| fields.iter().any(|f| f.0 == "Width")));
            let all = several::common_of(after.into_iter().zip(sorts).map(Ok)).unwrap();
            assert!(all.iter().any(|f| f.0 == "Locked" && f.1 == "yes") && !all.iter().any(|f| f.0 == "Width"), "{all:?}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Key by key, with the rows laid out again after each as the window does it.
    #[test]
    fn a_length_passes_the_old_one_while_it_is_typed() {
        use crate::engine::LengthUnit::{self, In, Mil, Mm};
        let press = |f: &mut Form, key: &str, typed: Option<&str>| {
            let at = f.active;
            let Value::Text(text) = &mut f.fields[at].value else { panic!() };
            text.key(key, false, false, typed);
            let Some(given) = f.newly_given() else { return };
            // As the board answers: the rows with these changes, in mm. What it cannot read lays nothing out.
            f.own.given = given;
            let Ok(asked) = f.own.asked(&f.own.given) else { return };
            let now: Vec<Row> = f.own.base.iter().map(|(k, v)| (k.clone(), find(&asked, k).unwrap_or(v).to_owned())).collect();
            f.lay_out_own(&now);
        };
        let open = |unit: LengthUnit, key: &str, mm: &str| {
            let base = rows(&[("Locked", "no"), (key, mm), ("Gap", "0.5")]);
            let mut f = blank(Kind::Own);
            f.own = Own { ids: vec![7], base: base.clone(), unit, lengths: [key.to_owned(), "Gap".into()].into(), ..Own::default() };
            f.lay_out_own(&base);
            f.active = f.fields.iter().position(|x| x.name == key).unwrap();
            f
        };
        let text = |f: &Form, key: &str| text_of(&f.fields.iter().find(|x| x.name == key).unwrap().value).unwrap().to_owned();
        let two = "Pattern offset F.Cu";
        for (unit, key, had, typed, saved) in [
            (Mm, "Width", "0.2", "0.254", "0.254"),
            (Mm, "X", "13", "13.5", "13.5"),
            (In, "Width", "0.254", "0.015", "0.381"),
            (Mil, "Width", "0.254", "100", "2.54"),
            (Mm, "Drill", "0.4", "0.45", "0.45"),
            (Mil, "Width", "0.254", "10 + 1mm", "1.254"),
            (Mm, two, "0.5, 0.25", "0.5, 0.254", "0.5, 0.254"),
        ] {
            let mut f = open(unit, key, had);
            for (i, c) in typed.char_indices() {
                press(&mut f, &c.to_string(), Some(&c.to_string()));
                assert_eq!(text(&f, key), &typed[..i + c.len_utf8()], "{typed} over {had}");
            }
            assert_eq!(f.own.asked(&f.own.given).unwrap(), rows(&[(key, saved)]), "{typed} over {had}");
        }
        // And back, one letter at a time.
        let mut f = open(Mil, "Width", "0.254");
        press(&mut f, "end", None);
        for left in ["10 mi", "10 m", "10 ", "10", "1", ""] {
            press(&mut f, "backspace", None);
            assert_eq!(text(&f, "Width"), left);
        }
        // The old value typed out in full is no change.
        let mut f = open(Mm, "Width", "0.2");
        for c in ["0", ".", "2"] {
            press(&mut f, c, Some(c));
        }
        assert_eq!((text(&f, "Width").as_str(), f.own.given.len()), ("0.2", 0));
        // It stays when another row changes, and a row that the change itself moves is filled in anew.
        set(&mut f, "Locked", "yes");
        f.own.given = f.newly_given().unwrap();
        f.lay_out_own(&rows(&[("Locked", "yes"), ("Width", "0.2"), ("Gap", "0.8")]));
        assert_eq!((text(&f, "Width").as_str(), text(&f, "Gap").as_str()), ("0.2", "0.8 mm"));
        let given = f.newly_given().unwrap_or(f.own.given.clone());
        assert_eq!(f.own.needed(given, |_| Some(f.own.base.clone())), rows(&[("Locked", "yes")]));
    }

    /// Two rounded pads: the radius goes with the size, until it is typed. Then it is what was typed,
    /// also when that is, or passes, what it was at first.
    #[test]
    fn a_row_that_another_moves_can_be_typed_back() {
        let base = rows(&[("Locked", "no"), ("Size X", "1"), ("Corner radius", "0.25")]);
        let board = |own: &Own, given: &[Row]| -> Option<Vec<Row>> {
            let asked = own.asked(given).ok()?;
            let of = |key: &str, now: &str| find(&asked, key).unwrap_or(now).to_owned();
            let size = of("Size X", "1");
            let radius = of("Corner radius", &format!("{}", size.parse::<f64>().unwrap() / 4.));
            Some(vec![("Locked".into(), of("Locked", "no")), ("Size X".into(), size), ("Corner radius".into(), radius)])
        };
        let settle = |f: &mut Form| {
            let Some(given) = f.newly_given() else { return };
            let given = f.own.needed(given, |rest| board(&f.own, rest));
            let now = board(&f.own, &given);
            f.own.given = given;
            if let Some(now) = now {
                f.lay_out_own(&now);
            }
        };
        let put = |f: &mut Form, key: &str, to: &str| {
            let at = f.fields.iter().position(|x| x.name == key).unwrap();
            f.active = at;
            let Value::Text(text) = &mut f.fields[at].value else { panic!() };
            text.key("a", true, false, None);
            for (i, c) in to.char_indices() {
                let Value::Text(text) = &mut f.fields[at].value else { panic!() };
                text.key(&c.to_string(), false, false, Some(&c.to_string()));
                settle(f);
                assert_eq!(f.typed(key).unwrap(), &to[..=i], "{key} {to}");
            }
        };
        let fresh = || {
            let mut f = blank(Kind::Own);
            f.own = Own { ids: vec![7, 8], base: base.clone(), lengths: ["Size X".to_owned(), "Corner radius".into()].into(), ..Own::default() };
            f.lay_out_own(&base);
            f
        };
        for first in [&[][..], &[("Corner radius", "0.3")], &[("Corner radius", "0.25")]] {
            let mut f = fresh();
            for (key, to) in first {
                put(&mut f, key, to);
            }
            put(&mut f, "Size X", "1.6");
            if first.is_empty() {
                assert_eq!(f.typed("Corner radius").unwrap(), "0.4 mm");
            }
            for to in ["0.254", "0.25"] {
                put(&mut f, "Corner radius", to);
                assert_eq!(f.own.given, rows(&[("Size X", "1.6"), ("Corner radius", to)]));
            }
            // Both back as they were is no change, and the radius goes with the size again.
            put(&mut f, "Size X", "1");
            assert!(f.own.given.is_empty(), "{:?}", f.own.given);
        }
        // A row that nothing else moves is no change at its old value, whatever else changes.
        let mut f = fresh();
        set(&mut f, "Locked", "yes");
        settle(&mut f);
        put(&mut f, "Size X", "1");
        assert_eq!(f.own.given, rows(&[("Locked", "yes")]));
    }
}
