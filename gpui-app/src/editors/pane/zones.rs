//! Which of the zones that overlap comes first, by KiCad's rules, and zones without their fill.
use super::*;
use crate::{editors::corners, engine::{Document, ZoneLine}};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Raise,
    Lower,
    Top,
    Bottom,
}

/// The zones at `from` and on without a gap, going up or down. None when they reach the end of
/// the numbers, so that nothing can give way.
fn row(by: &BTreeMap<u32, Vec<u64>>, from: Option<u32>, up: bool) -> Option<Vec<(u64, u32)>> {
    let mut out = vec![];
    let mut at = from?;
    while let Some(zones) = by.get(&at) {
        let next = if up { at.checked_add(1) } else { at.checked_sub(1) }?;
        out.extend(zones.iter().map(|id| (*id, next)));
        at = next;
    }
    Some(out)
}

/// The new priorities: the zone's own first, then of those that give way to it. Empty when it is
/// there already.
fn order(zones: &[ZoneLine], id: u64, to: Order) -> Result<Vec<(u64, u32)>, String> {
    let zone = zones.iter().find(|z| z.id == id).ok_or("Select one zone first")?;
    if zone.rule {
        return Err("A rule area has no priority".into());
    }
    let meets = |z: &&ZoneLine| z.id != id && !z.rule && z.layers.iter().any(|l| zone.layers.contains(l)) && corners::meet(&z.outline, &zone.outline);
    let others: Vec<&ZoneLine> = zones.iter().filter(meets).collect();
    if others.is_empty() {
        return Err("No other zone overlaps this one".into());
    }
    let own = zone.priority;
    if matches!(to, Order::Raise | Order::Lower) {
        let above = to == Order::Raise;
        let past = others.iter().filter(|z| if above { z.priority > own } else { z.priority < own });
        let Some(next) = (if above { past.min_by_key(|z| z.priority) } else { past.max_by_key(|z| z.priority) }) else { return Ok(vec![]) };
        let free = if above { next.priority.checked_add(1) } else { next.priority.checked_sub(1) };
        // At the end of the numbers the two change places.
        return Ok(match free {
            Some(p) => vec![(id, p)],
            None => vec![(id, next.priority), (next.id, own)],
        });
    }
    let up = to == Order::Top;
    let all = others.iter().map(|z| z.priority);
    let edge = if up { all.max() } else { all.min() }.unwrap_or(own);
    if if up { own >= edge } else { own <= edge } {
        return Ok(vec![]);
    }
    let mut by: BTreeMap<u32, Vec<u64>> = BTreeMap::new();
    for z in zones.iter().filter(|z| z.id != id && !z.rule) {
        by.entry(z.priority).or_default().push(z.id);
    }
    // Take the last one's place and send it back, or go past it. Whichever moves fewer zones.
    let past = if up { edge.checked_add(1) } else { edge.checked_sub(1) };
    let back = row(&by, Some(edge), !up).map(|r| (edge, r));
    let on = row(&by, past, up).zip(past).map(|(r, p)| (p, r));
    let (own, rest) = match (back, on) {
        (Some(a), Some(b)) => if a.1.len() <= b.1.len() { a } else { b },
        (a, b) => a.or(b).ok_or("The priorities have run out")?,
    };
    Ok([(id, own)].into_iter().chain(rest).collect())
}

impl KicadBloodPane {
    pub(super) fn order_zone(&mut self, to: Order) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let sheet = self.sheet()?;
        let Some(&id) = sheet.tools.selection.first().filter(|_| sheet.tools.selection.len() == 1) else {
            return Err("Select one zone first".into());
        };
        let new = order(&sheet.doc.zones()?, id, to)?;
        let Some(&(_, own)) = new.first() else {
            let end = if matches!(to, Order::Raise | Order::Top) { "above" } else { "below" };
            self.message = Some(format!("It is {end} all zones that it overlaps already"));
            return Ok(());
        };
        let changes = new.iter().map(|(id, p)| (*id, "Priority".to_owned(), p.to_string())).collect();
        self.apply(&[Edit::SetProperties { changes }])?;
        let others = match new.len() - 1 {
            0 => String::new(),
            1 => ", 1 other gave way".into(),
            n => format!(", {n} others gave way"),
        };
        self.message = Some(format!("Priority {own}{others}. B fills the zones again"));
        Ok(())
    }
    /// The zone in hand, when nothing else is.
    fn one_zone(&mut self) -> Result<ZoneLine, String> {
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let sheet = self.sheet()?;
        let one = sheet.tools.selection.first().filter(|_| sheet.tools.selection.len() == 1).copied();
        sheet.doc.zones()?.into_iter().find(|z| Some(z.id) == one).ok_or("Select one zone first".into())
    }
    /// The selected zones that touch, as one zone.
    pub(super) fn merge_zones(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let sheet = self.sheet()?;
        let mut ids: Vec<u64> = sheet.doc.zones()?.iter().map(|z| z.id).collect();
        ids.retain(|id| sheet.tools.selection.contains(id));
        if ids.len() < 2 {
            return Err("Select two or more zones first".into());
        }
        let found = sheet.doc.merging(&ids)?;
        let mut why: Vec<&str> = found.left.iter().map(|l| l.1.why()).collect();
        why.sort();
        why.dedup();
        let why = why.join(", ");
        if found.ids.len() < 2 {
            return Err(format!("These zones cannot become one: {why}"));
        }
        let n = found.ids.len();
        self.apply(&[Edit::MergeZones { ids: found.ids }])?;
        let left = if why.is_empty() { String::new() } else { format!("; {} left out ({why})", found.left.len()) };
        self.message = Some(format!("{n} zones are one now{left}. B fills it"));
        Ok(())
    }
    /// Take up drawing a cutout in the selected zone, or another zone with its settings.
    pub(super) fn zone_from(&mut self, cut: bool) -> Result<(), String> {
        let zone = self.one_zone()?;
        let tools = &mut self.sheet()?.tools;
        if let (false, Some(first)) = (zone.layers.contains(&tools.layer), zone.layers.first()) {
            tools.layer = first.clone();
        }
        tools.set_mode(Mode::ZoneFrom { id: zone.id, cut });
        let what = if cut { "cutout" } else { "new zone" };
        self.message = Some(format!("Click the corners of the {what}. A double click or End ends it, Backspace takes a corner back"));
        Ok(())
    }
    /// A second one like the selected zone: in its place on the active layer, or beside it when it
    /// is on that layer already.
    pub(super) fn copy_zone(&mut self) -> Result<(), String> {
        let zone = self.one_zone()?;
        let sheet = self.sheet()?;
        let to = sheet.tools.layer.clone();
        let layer = (!zone.layers.contains(&to)).then_some(to);
        let delta = if layer.is_some() { [0.; 2] } else { [1.; 2] };
        let on = layer.as_ref().map_or("1 mm beside it. For another layer make that one active first".to_string(), |l| format!("on {l}. B fills it"));
        self.apply(&[Edit::CopyZone { id: zone.id, delta, points: None, layer }])?;
        self.message = Some(format!("Zone duplicated {on}"));
        Ok(())
    }
    /// What to say, and whether there is still a zone to go on with.
    pub(super) fn after_zone(&mut self, edits: &[Edit]) {
        let said = match edits {
            [Edit::CutZone { id, .. }] => {
                let Ok(sheet) = self.sheet() else { return };
                if sheet.doc.zones().is_ok_and(|all| all.iter().any(|z| z.id == *id)) {
                    "Zone cut. Draw another cutout, or Esc. B fills it"
                } else {
                    sheet.tools.set_mode(Mode::Select);
                    "The cutout took the whole zone. Undo brings it back"
                }
            }
            [Edit::CopyZone { points: Some(_), .. }] => "Zone added. B fills it",
            _ => return,
        };
        self.message = Some(said.into());
    }
    /// For person-driven board dialogs, properties panel edits, and zone drawing:
    /// deduplicate a top-level board zone's name only when a new zone has a non-empty
    /// name or the person actually changed an existing zone's `"Name"` property.
    /// Agents and API calls bypass this and keep the exact name they requested.
    pub(super) fn deduplicate_person_zone_names(&mut self, edits: &mut [Edit]) -> Result<Option<String>, String> {
        if self.mode() != EditorMode::Pcb || !edits.iter().any(may_name_zone) {
            return Ok(None);
        }
        let board_zones = self.sheet()?.doc.board_zone_names_by_id()?;
        Ok(deduplicate_person_zone_edits(edits, &board_zones))
    }

    /// Take the copper out of the selected zones, or of all.
    pub(super) fn unfill(&mut self, all: bool) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("This works on a board".into());
        }
        let sheet = self.sheet()?;
        let mut zones = sheet.doc.zones()?;
        zones.retain(|z| z.filled && (all || sheet.tools.selection.contains(&z.id)));
        if zones.is_empty() {
            return Err(if all { "No zone is filled" } else { "Select a filled zone first" }.into());
        }
        let held = sheet.tools.selection.clone();
        let n = zones.len();
        self.apply(&[Edit::Unfill { ids: zones.iter().map(|z| z.id).collect() }])?;
        self.sheet()?.tools.selection = held;
        self.message = Some(format!("{n} zone{} emptied. B fills all", if n == 1 { "" } else { "s" }));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Document, Edit, Order, ZoneLine, order};

    fn zone(id: u64, priority: u32, x: f64) -> ZoneLine {
        let outline = vec![vec![[x, 0.], [x + 10., 0.], [x + 10., 10.], [x, 10.]]];
        ZoneLine { id, priority, layers: vec!["F.Cu".into()], outline, rule: false, filled: true }
    }

    #[test]
    fn a_zone_goes_past_those_it_overlaps() {
        // 1 overlaps 2 and 3. 4 is elsewhere, but its number counts when others give way.
        let mut zones = vec![zone(1, 0, 0.), zone(2, 3, 5.), zone(3, 5, 8.), zone(4, 4, 50.)];
        assert_eq!(order(&zones, 1, Order::Raise), Ok(vec![(1, 4)]));
        assert_eq!(order(&zones, 1, Order::Lower), Ok(vec![]));
        // Past 5 nothing is in the way; at 5 three would have to move down.
        assert_eq!(order(&zones, 1, Order::Top), Ok(vec![(1, 6)]));
        zones.push(zone(5, 6, 80.));
        zones.push(zone(6, 7, 80.));
        zones.push(zone(7, 8, 80.));
        zones.push(zone(8, 9, 80.));
        assert_eq!(order(&zones, 1, Order::Top), Ok(vec![(1, 5), (3, 4), (4, 3), (2, 2)]));
        assert_eq!(order(&zones, 3, Order::Lower), Ok(vec![(3, 2)]));
        // Nothing is below 0, so the others go up.
        assert_eq!(order(&zones, 3, Order::Bottom), Ok(vec![(3, 0), (1, 1)]));
        assert_eq!(order(&zones, 2, Order::Lower), Ok(vec![(2, 0), (1, 3)]));
        assert_eq!(order(&zones, 4, Order::Raise).unwrap_err(), "No other zone overlaps this one");
    }
    #[test]
    fn only_zones_on_the_same_layer_count() {
        let mut zones = vec![zone(1, 0, 0.), zone(2, 3, 5.)];
        zones[1].layers = vec!["B.Cu".into()];
        assert!(order(&zones, 1, Order::Raise).is_err());
        zones[1].layers.push("F.Cu".into());
        assert_eq!(order(&zones, 1, Order::Raise), Ok(vec![(1, 4)]));
        zones[1].rule = true;
        assert!(order(&zones, 1, Order::Raise).is_err() && order(&zones, 2, Order::Raise).is_err());
        // One inside the other overlaps too, without their sides meeting.
        zones[1].rule = false;
        zones[1].outline = vec![vec![[2., 2.], [3., 2.], [3., 3.]]];
        assert_eq!(order(&zones, 1, Order::Top), Ok(vec![(1, 4)]));
    }

    #[test]
    fn person_zone_name_deduplication_renames_only_when_changed_and_reports_note() {
        use crate::editors::tools::{Form, ZoneSpec};

        let existing = vec![
            (10, "GND_POUR".to_string()),
            (11, "OTHER".to_string()),
            (12, "DUP".to_string()),
            (13, "DUP".to_string()),
        ];

        // 1. Changing OTHER -> GND_POUR renames to GND_POUR_1 and returns exact note.
        let mut edits = vec![Edit::SetProperty { id: 11, key: "Zone name".into(), value: "GND_POUR".into() }];
        let note = super::deduplicate_person_zone_edits(&mut edits, &existing);
        assert_eq!(note.as_deref(), Some("GND_POUR is already used; this zone is now GND_POUR_1."));
        assert!(matches!(&edits[0], Edit::SetProperty { value, .. } if value == "GND_POUR_1"));

        // 2. Unrelated property edit on a legacy duplicate zone (12, "DUP") does NOT touch its name.
        let mut edits = vec![Edit::SetProperty { id: 12, key: "Priority".into(), value: "2".into() }];
        assert_eq!(super::deduplicate_person_zone_edits(&mut edits, &existing), None);

        // 3. Passing the zone's own unchanged name ("DUP") does NOT rename it.
        let mut edits = vec![Edit::SetProperty { id: 12, key: "Zone name".into(), value: "DUP".into() }];
        assert_eq!(super::deduplicate_person_zone_edits(&mut edits, &existing), None);
        assert!(matches!(&edits[0], Edit::SetProperty { value, .. } if value == "DUP"));

        // 4. Clearing a zone's name to "" is allowed with no note.
        let mut edits = vec![Edit::SetProperty { id: 10, key: "Zone name".into(), value: String::new() }];
        assert_eq!(super::deduplicate_person_zone_edits(&mut edits, &existing), None);

        // 5. Multi-select SetProperties setting Zone name="GND_POUR" on zones 11 and 12 gives GND_POUR_1 and GND_POUR_2.
        let mut edits = vec![Edit::SetProperties {
            changes: vec![
                (11, "Zone name".into(), "GND_POUR".into()),
                (12, "Zone name".into(), "GND_POUR".into()),
            ],
        }];
        let note = super::deduplicate_person_zone_edits(&mut edits, &existing).unwrap();
        assert!(note.contains("GND_POUR_1") && note.contains("GND_POUR_2"), "{note}");
        if let Edit::SetProperties { changes } = &edits[0] {
            assert_eq!(changes[0].2, "GND_POUR_1");
            assert_eq!(changes[1].2, "GND_POUR_2");
        }

        // 6. New zone drawn by the person with a used name gets deduplicated and reports note.
        let mut edits = vec![Edit::Zone {
            layer: "F.Cu".into(),
            points: vec![[0., 0.], [5., 0.], [5., 5.]],
            spec: ZoneSpec { name: "GND_POUR".into(), ..Default::default() },
        }];
        let note = super::deduplicate_person_zone_edits(&mut edits, &existing);
        assert_eq!(note.as_deref(), Some("GND_POUR is already used; this zone is now GND_POUR_1."));
        assert!(matches!(&edits[0], Edit::Zone { spec, .. } if spec.name == "GND_POUR_1"));

        // 7. Convert to zone with used name gets deduplicated too; non-zone ID (999) is untouched.
        let mut edits = vec![
            Edit::Convert {
                ids: vec![1],
                to: Form::Zone { spec: ZoneSpec { name: "GND_POUR".into(), ..Default::default() } },
                layer: "F.Cu".into(),
                keep: false,
                around: None,
            },
            Edit::SetProperty { id: 999, key: "Zone name".into(), value: "GND_POUR".into() },
        ];
        let note = super::deduplicate_person_zone_edits(&mut edits, &existing);
        assert_eq!(note.as_deref(), Some("GND_POUR is already used; this zone is now GND_POUR_1."));
        assert!(matches!(&edits[1], Edit::SetProperty { value, .. } if value == "GND_POUR"));

        // 8. Exchanging two zones' names in one step (GND_POUR <-> OTHER) needs no _1 suffix.
        let mut edits = vec![Edit::SetProperties {
            changes: vec![
                (10, "Zone name".into(), "OTHER".into()),
                (11, "Zone name".into(), "GND_POUR".into()),
            ],
        }];
        assert_eq!(super::deduplicate_person_zone_edits(&mut edits, &existing), None);
        if let Edit::SetProperties { changes } = &edits[0] {
            assert_eq!(changes[0].2, "OTHER");
            assert_eq!(changes[1].2, "GND_POUR");
        }
    }

    #[test]
    #[ignore = "requires the real Blood library"]
    fn real_engine_agent_zone_edits_keep_exact_name_while_person_deduplicates() {
        use crate::editors::tools::ZoneSpec;

        let dir = tempfile::tempdir().unwrap();
        let pcb = dir.path().join("zones_d3.kicad_pcb");
        std::fs::write(
            &pcb,
            r#"(kicad_pcb (version 20260206) (generator "pcbnew") (generator_version "10.0")
              (general (thickness 1.6)) (paper "A4")
              (layers (0 "F.Cu" signal) (2 "B.Cu" signal))
              (setup (pad_to_mask_clearance 0))
              (zone (net 0) (net_name "") (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000010") (name "GND_POUR")
                (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2)
                (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
                (polygon (pts (xy 10 10) (xy 20 10) (xy 20 20) (xy 10 20))))
              (zone (net 0) (net_name "") (layer "F.Cu") (uuid "11111111-0000-4000-8000-000000000011") (name "OTHER")
                (hatch edge 0.5) (connect_pads (clearance 0.2)) (min_thickness 0.2)
                (fill (thermal_gap 0.5) (thermal_bridge_width 0.5))
                (polygon (pts (xy 30 10) (xy 40 10) (xy 40 20) (xy 30 20)))))"#,
        )
        .unwrap();
        let mut doc = Document::open(&pcb).unwrap();
        let before = doc.text().unwrap();
        let other = doc.find("11111111-0000-4000-8000-000000000011").unwrap();

        // Agent/API path: Edit::Zone and Edit::SetProperty keep the exact requested name "GND_POUR".
        let made = doc
            .apply(&Edit::Zone {
                layer: "F.Cu".into(),
                points: vec![[50., 10.], [60., 10.], [60., 20.], [50., 20.]],
                spec: ZoneSpec { name: "GND_POUR".into(), ..Default::default() },
            })
            .unwrap();
        let names = doc.board_zone_names_by_id().unwrap();
        assert_eq!(names.iter().find(|(id, _)| *id == made[0]).unwrap().1, "GND_POUR");
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);

        doc.apply(&Edit::SetProperty { id: other, key: "Zone name".into(), value: "GND_POUR".into() }).unwrap();
        let names = doc.board_zone_names_by_id().unwrap();
        assert_eq!(names.iter().find(|(id, _)| *id == other).unwrap().1, "GND_POUR");
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);

        // Person path: deduplicate_person_zone_edits renames OTHER -> GND_POUR_1 with note.
        let mut person_edits = vec![Edit::SetProperty { id: other, key: "Zone name".into(), value: "GND_POUR".into() }];
        let existing = doc.board_zone_names_by_id().unwrap();
        let note = super::deduplicate_person_zone_edits(&mut person_edits, &existing);
        assert_eq!(note.as_deref(), Some("GND_POUR is already used; this zone is now GND_POUR_1."));
        doc.apply(&person_edits[0]).unwrap();
        let names = doc.board_zone_names_by_id().unwrap();
        assert_eq!(names.iter().find(|(id, _)| *id == other).unwrap().1, "GND_POUR_1");
        doc.undo().unwrap();
        assert_eq!(doc.text().unwrap(), before);
    }
}

const ZONE_NAME_KEY: &str = "Zone name";

fn may_name_zone(edit: &Edit) -> bool {
    match edit {
        Edit::Zone { spec, .. } => !spec.name.is_empty(),
        Edit::Convert { to: crate::editors::tools::Form::Zone { spec }, .. } => !spec.name.is_empty(),
        Edit::SetProperty { key, .. } => key == ZONE_NAME_KEY,
        Edit::SetProperties { changes } => changes.iter().any(|(_, k, _)| k == ZONE_NAME_KEY),
        _ => false,
    }
}

pub(super) fn format_zone_rename_note(renamed: &[(String, String)]) -> Option<String> {
    match renamed {
        [] => None,
        [(old, new)] => Some(format!("{old} is already used; this zone is now {new}.")),
        many => Some(
            many.iter()
                .map(|(old, new)| format!("{old} is already used; zone is now {new}."))
                .collect::<Vec<_>>()
                .join(" "),
        ),
    }
}

pub(super) fn deduplicate_person_zone_edits(
    edits: &mut [Edit],
    board_zones: &[(u64, String)],
) -> Option<String> {
    let by_id: HashMap<u64, String> = board_zones.iter().cloned().collect();
    // First pass: find which existing zones actually change their name in this edit batch,
    // so swapping names (A -> B and B -> A) does not collide with pre-edit names.
    let mut changing_ids: HashSet<u64> = HashSet::new();
    for edit in edits.iter() {
        match edit {
            Edit::SetProperty { id, key, value } if key == ZONE_NAME_KEY => {
                if by_id.get(id).is_some_and(|cur| cur != value) {
                    changing_ids.insert(*id);
                }
            }
            Edit::SetProperties { changes } => {
                for (id, key, value) in changes {
                    if key == ZONE_NAME_KEY && by_id.get(id).is_some_and(|cur| cur != value) {
                        changing_ids.insert(*id);
                    }
                }
            }
            _ => {}
        }
    }

    // Seed `used` with every top-level zone whose name is staying fixed after this edit.
    let mut used: HashSet<String> = HashSet::new();
    for (id, name) in &by_id {
        if !changing_ids.contains(id) && !name.is_empty() {
            used.insert(name.clone());
        }
    }

    let mut renamed: Vec<(String, String)> = Vec::new();
    fn adjust_existing(
        changing_ids: &HashSet<u64>,
        used: &mut HashSet<String>,
        renamed: &mut Vec<(String, String)>,
        id: u64,
        value: &mut String,
    ) {
        if !changing_ids.contains(&id) || value.is_empty() {
            return;
        }
        let next = Document::make_unique_zone_name(value, used);
        if next != *value {
            renamed.push((value.clone(), next.clone()));
            *value = next;
        }
    }

    for edit in edits.iter_mut() {
        match edit {
            Edit::Zone { spec, .. }
            | Edit::Convert { to: crate::editors::tools::Form::Zone { spec }, .. } => {
                if !spec.name.is_empty() {
                    let next = Document::make_unique_zone_name(&spec.name, &mut used);
                    if next != spec.name {
                        renamed.push((spec.name.clone(), next.clone()));
                        spec.name = next;
                    }
                }
            }
            Edit::SetProperty { id, key, value } if key == ZONE_NAME_KEY => {
                adjust_existing(&changing_ids, &mut used, &mut renamed, *id, value);
            }
            Edit::SetProperties { changes } => {
                for (id, key, value) in changes.iter_mut() {
                    if key == ZONE_NAME_KEY {
                        adjust_existing(&changing_ids, &mut used, &mut renamed, *id, value);
                    }
                }
            }
            _ => {}
        }
    }

    format_zone_rename_note(&renamed)
}
