//! Takes chosen settings over from another board and its project.
use std::path::Path;

use serde_json::Value;

use super::defaults::put_mask;
use super::{BoardSetup, RENAMED, Sexpr, Source, put_defaults};
use crate::engine::Document;

/// As in KiCad's "Import Settings from Another Board".
pub const PARTS: [&str; 15] = [
    "Board layers and physical stackup",
    "Solder mask/paste defaults",
    "Zone hatched fill offsets",
    "Text & graphics default properties",
    "Text & graphics formatting",
    "Design rule constraints",
    "Predefined track & via dimensions",
    "Zone defaults",
    "Teardrop defaults",
    "Length-tuning pattern defaults",
    "Net classes",
    "Component classes",
    "Tuning profiles",
    "Custom rules",
    "Violation severities",
];
/// As in the same page of KiCad's Schematic Setup.
const SHEET_PARTS: [&str; 11] = [
    "Formatting preferences",
    "Annotation preferences",
    "Field name templates",
    "BOM presets",
    "BOM format presets",
    "Compare symbol with library settings",
    "Violation severities",
    "Pin conflict map",
    "Net classes",
    "Bus alias definitions",
    "Text variables",
];
const BOARD: &str = "/board/design_settings";

struct Other {
    project: Value,
    general: Sexpr,
    layers: Sexpr,
    setup: Sexpr,
    rules: String,
}
impl Other {
    fn read(path: &Path) -> Result<Self, String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let doc = Document::open(path).map_err(|e| format!("{name}: {e}"))?;
        let file = Source::open(path.with_extension("kicad_pro"))?;
        let mut project = file.json()?;
        // By the names the settings have now.
        if project.pointer(&format!("{BOARD}/meta/version")).and_then(Value::as_i64).is_some_and(|v| v < 4) {
            for parent in ["rules", "rule_severities"] {
                let Some(all) = project.pointer_mut(&format!("{BOARD}/{parent}")).and_then(Value::as_object_mut) else { continue };
                for (new, old) in RENAMED {
                    if let Some(v) = all.shift_remove(old) && !all.contains_key(new) {
                        all.insert(new.into(), v);
                    }
                }
            }
        }
        let rules = Source::open(path.with_extension("kicad_dru"))?.read.unwrap_or_default();
        Ok(Self {
            project,
            general: doc.section("general")?,
            layers: doc.section("layers")?,
            setup: doc.section("setup")?,
            rules: String::from_utf8(rules).map_err(|_| format!("The custom rules of {name} are not UTF-8 text"))?,
        })
    }
}

impl BoardSetup {
    /// What can be taken over from the other one.
    pub fn import_parts(&self) -> &'static [&'static str] {
        if self.is_schematic() { &SHEET_PARTS } else { &PARTS }
    }
    /// What the person chose in the file picker.
    pub fn pick(&mut self, path: Option<std::path::PathBuf>) {
        let Some(path) = path else { return };
        let (kind, what) = if self.is_schematic() { ("kicad_pro", "project") } else { ("kicad_pcb", "board") };
        if !path.extension().is_some_and(|e| e.eq_ignore_ascii_case(kind)) {
            self.error = Some(format!("Choose a KiCad {what}, a .{kind} file"));
            return;
        }
        (self.error, self.said) = (None, None);
        self.import_from = Some(path);
    }
    /// Nothing is changed when one of the parts cannot be taken over, and nothing is written before Save.
    pub(super) fn take_over(&mut self, path: &Path, parts: [bool; PARTS.len()], doc: &mut Document) -> Result<(), String> {
        if !parts.contains(&true) {
            return Err("Choose what to import first".into());
        }
        let own = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
        if own(path) == own(doc.path()) {
            return Err("This is the board that is open. Choose another one".into());
        }
        let from = Other::read(path)?;
        let has_project = !from.project.as_object().is_none_or(|p| p.is_empty());
        if !has_project && parts.iter().enumerate().any(|(n, on)| *on && ![0, 1, 2, 13].contains(&n)) {
            return Err("There is no project file beside that board, so it only has layers, mask defaults, hatch offsets and custom rules to give".into());
        }
        if parts[0] {
            self.take_layers(&from, doc)?;
        }
        if parts[1] {
            for key in ["pad_to_mask_clearance", "solder_mask_min_width", "pad_to_paste_clearance", "pad_to_paste_clearance_ratio", "allow_soldermask_bridges_in_footprints"] {
                put_mask(self.part_mut("setup"), key, from.setup.get(key).cloned());
            }
            if has_project {
                self.take(&from, "rules/solder_mask_to_copper_clearance");
            }
        }
        if parts[2] {
            let mut all = from.setup.get("zone_defaults").cloned().unwrap_or_else(|| super::list("zone_defaults", []));
            let copper = self.copper();
            all.items_mut().retain(|n| n.get("layer").is_none_or(|l| copper.contains(&l.arg(0))));
            if all.items().len() > 1 && self.version.is_some_and(|v| v < super::offsets::SINCE) {
                return Err(super::offsets::OLDER.into());
            }
            put_defaults(self.part_mut("setup"), all);
        }
        if parts[3] {
            for key in self.keys_of(&from, "defaults") {
                if key != "zones" && !key.starts_with("apply_defaults_to_fp_") {
                    self.take(&from, &format!("defaults/{key}"));
                }
            }
        }
        if parts[4] {
            for key in self.keys_of(&from, "defaults").into_iter().filter(|k| k.starts_with("apply_defaults_to_fp_")) {
                self.take(&from, &format!("defaults/{key}"));
            }
            for (row, usual) in [(0, 12.), (1, 3.)] {
                let v = from.setup.get("pcbplotparams").and_then(|p| p.get(super::defaults::FORMAT[row].key)).and_then(|n| n.num(0));
                self.set_dash(row, v.unwrap_or(usual))?;
            }
        }
        if parts[5] {
            for key in self.keys_of(&from, "rules") {
                if key != "solder_mask_to_copper_clearance" {
                    self.take(&from, &format!("rules/{key}"));
                }
            }
            self.drop_old_names("rules");
            self.take(&from, "zones_allow_external_fillets");
        }
        let lists: [(usize, &[&str]); 4] = [
            (6, &["track_widths", "via_dimensions", "diff_pair_dimensions", "via_stack_presets"]),
            (7, &["defaults/zones"]),
            (8, &["teardrop_options", "teardrop_parameters"]),
            (9, &["tuning_pattern_settings"]),
        ];
        for (_, keys) in lists.iter().filter(|l| parts[l.0]) {
            keys.iter().for_each(|k| self.take(&from, k));
        }
        if parts[10] {
            self.copy_at(&from.project, "/net_settings/classes");
            self.copy_at(&from.project, "/net_settings/netclass_patterns");
        }
        if parts[11] {
            self.copy_at(&from.project, "/component_class_settings");
        }
        if parts[12] {
            self.copy_at(&from.project, "/tuning_profiles");
        }
        if parts[13] && self.rules.text != from.rules {
            let all = 0..self.rules.text.len();
            self.rules.splice(all, &from.rules);
        }
        if parts[14] {
            self.take(&from, "rule_severities");
            self.drop_old_names("rule_severities");
            self.name_checks();
        }
        self.chosen = [0; 4];
        Ok(())
    }
    /// The keys that either project has under one of the board's settings.
    fn keys_of(&self, from: &Other, parent: &str) -> Vec<String> {
        let mut all: Vec<String> = [&from.project, &self.project].iter().filter_map(|p| p.pointer(&format!("{BOARD}/{parent}"))?.as_object()).flat_map(|m| m.keys().cloned()).collect();
        all.sort_unstable();
        all.dedup();
        all
    }
    fn drop_old_names(&mut self, parent: &str) {
        if let Some(all) = self.project.pointer_mut(&format!("{BOARD}/{parent}")).and_then(Value::as_object_mut) {
            for (new, old) in RENAMED {
                if all.contains_key(new) {
                    all.shift_remove(old);
                }
            }
        }
    }
    fn take(&mut self, from: &Other, key: &str) {
        self.copy_at(&from.project, &format!("{BOARD}/{key}"));
    }
    /// As the other project has it. What that one leaves to KiCad is left to KiCad here too.
    pub(super) fn copy_at(&mut self, from: &Value, at: &str) {
        match from.pointer(at) {
            Some(v) => *self.place(at, v.clone()) = v.clone(),
            None => {
                let (parent, key) = at.rsplit_once('/').unwrap_or_default();
                if let Some(all) = self.project.pointer_mut(parent).and_then(Value::as_object_mut) {
                    all.shift_remove(key);
                }
            }
        }
    }
    fn take_layers(&mut self, from: &Other, doc: &mut Document) -> Result<(), String> {
        let names = |n: &Sexpr| n.items().iter().skip(1).map(|l| l.arg(0)).collect::<Vec<_>>();
        let new = names(&from.layers);
        let gone: Vec<String> = names(self.part("layers")).into_iter().filter(|l| !new.contains(l)).collect();
        super::unused(&gone, doc)?;
        *self.part_mut("layers") = from.layers.clone();
        if let Some(t) = from.general.get("thickness") {
            self.part_mut("general").set(t.clone());
        }
        let setup = self.part_mut("setup").items_mut();
        setup.retain(|n| n.key() != "stackup");
        if let Some(s) = from.setup.get("stackup") {
            setup.insert(1, s.clone());
        }
        // Offsets of layers that went have nothing to move.
        if let Some(mut all) = self.part("setup").get("zone_defaults").cloned() {
            gone.iter().for_each(|l| super::offsets::set(&mut all, l, None, <[Sexpr]>::len));
            put_defaults(self.part_mut("setup"), all);
        }
        Ok(())
    }
}
