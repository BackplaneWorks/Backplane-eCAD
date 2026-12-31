//! What limits an item of a board, or two of them: the reports of KiCad's Clearance Resolution and
//! Constraints Resolution, worked out by the engine that also runs DRC.
use super::fill::Copy;
use super::*;
use serde_json::json;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// What a part of the report is about, and the items it names.
    Head,
    Item,
    Text,
    Result,
    Gap,
}
#[derive(Debug, PartialEq, serde::Deserialize)]
pub struct Part {
    /// The layer it is for, when a page has several.
    pub name: String,
    pub lines: Vec<(Kind, String)>,
}
#[derive(Debug, PartialEq, serde::Deserialize)]
pub struct Page {
    pub title: String,
    pub parts: Vec<Part>,
}

/// The question with a copy of the board, for another thread to answer.
pub struct Question {
    text: Vec<u8>,
    ask: Value,
}
impl Question {
    pub fn answer(&self) -> Result<Vec<Page>, String> {
        read(Copy::open(&self.text)?.ask("ExplainConstraint", &self.ask, 1 << 16)?)
    }
    /// The ids of the items a rule is about.
    pub fn items(&self) -> Result<Vec<String>, String> {
        let mut reply = Copy::open(&self.text)?.ask("ExplainConstraint", &self.ask, 1 << 20)?;
        if reply["ok"] != true {
            return Err(reply["error"].as_str().unwrap_or("Blood gave no answer").to_owned());
        }
        serde_json::from_value(reply["items"].take()).map_err(|e| format!("Invalid Blood answer: {e}"))
    }
}

fn read(mut reply: Value) -> Result<Vec<Page>, String> {
    if reply["ok"] != true {
        return Err(reply["error"].as_str().unwrap_or("Blood gave no report").to_owned());
    }
    serde_json::from_value(reply["pages"].take()).map_err(|e| format!("Invalid Blood report: {e}"))
}

impl Doc {
    /// The selection as KiCad counts it: a group in the scope of `entered` is one item.
    pub(super) fn counted(&self, ids: &[u64], entered: Option<u64>) -> Vec<u64> {
        let mut out = vec![];
        for &id in ids {
            let whole = Session::owner(self, id).unwrap_or(id);
            let item = self.groups.child_group_in(whole, entered).unwrap_or(id);
            if !out.contains(&item) {
                out.push(item);
            }
        }
        out
    }
    /// `other` is the second item of a clearance, `layer` the active one.
    pub(super) fn question(&mut self, path: &Path, item: u64, other: Option<u64>, layer: &str, units: &str) -> R<Question> {
        if self.kind != KB_DOC_BOARD {
            return Err("This works on boards".into());
        }
        let mut ask = json!({"path": path.to_string_lossy(), "a": self.uuid(item)?, "layer": layer, "units": units});
        if let Some(other) = other {
            ask["b"] = json!(self.uuid(other)?);
        }
        // The rules can go by the values of the variant shown.
        if let Some(variant) = agents::current_variant(self.h, 3)? {
            ask["variant"] = json!(variant);
        }
        Ok(Question { text: self.render()?, ask })
    }
    /// What the rule of this name in `rules` is about. With no name the rules are only read.
    pub(super) fn rule_question(&mut self, path: &Path, rules: &str, name: &str) -> R<Question> {
        if self.kind != KB_DOC_BOARD {
            return Err("This works on boards".into());
        }
        let mut ask = json!({"path": path.to_string_lossy(), "rule": name, "rules": rules});
        if let Some(variant) = agents::current_variant(self.h, 3)? {
            ask["variant"] = json!(variant);
        }
        Ok(Question { text: self.render()?, ask })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_is_read_and_a_refusal_is_said() {
        let reply = json!({"ok": true, "revision": 3, "pages": [{"title": "F.Cu", "parts": [{"name": "F.Cu", "lines": [["head", "For:"], ["result", "0.2 mm"]]}]}]});
        let lines = vec![(Kind::Head, "For:".into()), (Kind::Result, "0.2 mm".into())];
        assert_eq!(read(reply), Ok(vec![Page { title: "F.Cu".into(), parts: vec![Part { name: "F.Cu".into(), lines }] }]));
        assert_eq!(read(json!({"ok": false, "error": "no"})), Err("no".into()));
        assert!(read(json!({"ok": true, "pages": [{"title": 1}]})).is_err());
    }

    /// The same words as KiCad's dialogs, for text that was not saved, and a group as one item.
    #[test]
    #[ignore = "requires the real Blood library"]
    fn a_clearance_is_told_by_the_real_engine() {
        let dir = std::env::temp_dir().join(format!("resolution-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("r.kicad_pcb");
        let id = |n: u32| format!("33333333-3333-4333-8333-3333333333{n:02}");
        let track = |n, y: f64, net: &str| format!("(segment (start 5 {y}) (end 25 {y}) (width 0.5) (layer \"F.Cu\") (net \"{net}\") (uuid \"{}\"))", id(n));
        let board = format!("(kicad_pcb (version 20260826) (generator \"pcbnew\") (general (thickness 1.6)) (paper \"A4\") (layers (0 \"F.Cu\" signal) (2 \"B.Cu\" signal)) (variants (variant (name \"Lab\")))\n(footprint \"R\" (layer \"F.Cu\") (uuid \"{}\") (at 15 20) (property \"Value\" \"10k\" (at 0 0) (layer \"F.Cu\")) (pad \"1\" smd rect (at 0 0) (size 2 2) (layers \"F.Cu\") (net \"D\") (uuid \"{}\")) (pad \"2\" smd rect (at 4 0) (size 2 2) (layers \"F.Cu\") (net \"E\") (uuid \"{}\")) (variant (name \"Lab\") (field (name \"Value\") (value \"20k\"))))\n{}\n{}\n{}\n(group \"\" (uuid \"{}\") (members \"{}\" \"{}\")))", id(30), id(31), id(32), track(1, 10., "A"), track(2, 12., "B"), track(3, 14., "C"), id(9), id(2), id(3));
        std::fs::write(&path, board).unwrap();
        std::fs::write(dir.join("r.kicad_dru"), "(version 1)\n(rule far (constraint clearance (min 0.7mm)))\n(rule lab (constraint physical_clearance (min 0.9mm)) (condition \"A.getField('Value') == '20k'\"))\n").unwrap();
        let mut doc = Document::open(&path).unwrap();
        let scene = doc.scene().unwrap();
        let mut at = |y: f64| doc.hits_seen([15., y], 0.1, &scene).unwrap()[0];
        let (a, b, c) = (at(10.), at(12.), at(14.));
        let one = doc.counted(&[b, c], None).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(doc.counted(&[b, c], Some(one[0])).unwrap(), [b, c]);
        assert_eq!(doc.counted(&[a, b, c], None).unwrap().len(), 2);
        for other in [b, one[0]] {
            let pages = doc.question(a, Some(other), "F.Cu", "mm").unwrap().answer().unwrap();
            assert_eq!(pages[0].title, "F.Cu");
            assert_eq!(pages[0].parts[0].lines.last().unwrap(), &(Kind::Result, "Resolved min clearance: 0.7 mm.".to_owned()));
        }
        assert_eq!(doc.question(a, None, "F.Cu", "mils").unwrap().answer().unwrap()[0].title, "Track Width");
        assert_eq!(doc.question(a, Some(a), "F.Cu", "mm").unwrap().answer().unwrap_err(), "Select two different items for clearance resolution.");
        // The variant that is shown decides about a rule that goes by a value.
        let part = doc.find(&id(30)).unwrap();
        let mut least = || {
            let pages = doc.question(part, Some(a), "F.Cu", "mm").unwrap().answer().unwrap();
            pages.last().unwrap().parts[0].lines.last().unwrap().1.clone()
        };
        assert_eq!(least(), "No 'physical_clearance' constraints in effect on F.Cu.");
        // The first request starts what keeps the variant.
        let _ = agents::person_call("kiapi.common.commands.GetVersion", &[]);
        agents::set_current_variant_for_path(&path, 3, Some("Lab")).unwrap();
        assert_eq!(agents::current_variant_for_path(&path, 3).unwrap().as_deref(), Some("Lab"));
        assert_eq!(least(), "Resolved min clearance: 0.9 mm.");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
