//! Cut, copy and paste between sheets, boards, windows and KiCad.
use super::*;
use crate::editors::sexpr;
use std::borrow::Cow;

fn count(n: usize) -> String {
    if n == 1 { "1 item".into() } else { format!("{n} items") }
}

/// The project's choices in Annotate.
pub(super) struct Rules {
    pub(super) start: u64,
    /// So many numbers for each page.
    pub(super) by: Option<u64>,
    pub(super) shared: bool,
    pub(super) sort_by_y: bool,
    /// New sheets take the next free reference suffix.
    pub(super) next_suffix: bool,
}
impl Rules {
    /// As the project of this root sheet has them.
    fn read(root: Option<&Path>) -> Self {
        let file = root.map(|f| f.with_extension("kicad_pro"));
        let project: serde_json::Value = file.and_then(|f| std::fs::read(f).ok()).and_then(|b| crate::engine::jsonc::parse(&b).ok()).unwrap_or_default();
        let how = &project["schematic"];
        Self {
            start: how["annotate_start_num"].as_u64().unwrap_or(0),
            by: match how["annotation"]["method"].as_u64() {
                Some(1) => Some(100),
                Some(2) => Some(1000),
                _ => None,
            },
            shared: how["annotation"]["reused_sheet_suffixes"].as_bool() == Some(true),
            sort_by_y: how["annotation"]["sort_order"].as_u64() == Some(1),
            next_suffix: how["annotation"]["increment_pasted_suffix"].as_bool() != Some(false),
        }
    }
    /// On the sheet in this place of the page order, numbers by the page come after this.
    pub(super) fn after(&self, place: usize) -> Option<u64> {
        self.by.map(|n| (place as u64 + 1) * n)
    }
}

impl KicadBloodPane {
    /// The selection, or what is under the cursor, onto the clipboard.
    pub(super) fn copy(&mut self, cut: bool, cx: &mut Context<Self>) -> Result<(), String> {
        self.copy_by(cut, None, cx)
    }
    /// The same, held by this point.
    pub(super) fn copy_by(&mut self, cut: bool, by: Option<XY>, cx: &mut Context<Self>) -> Result<(), String> {
        let (sheet, filter) = self.picked()?;
        let spared = cut && !filter.is_enabled(ui::FilterCategory::LockedItems);
        let _turn = sheet.doc.turn()?;
        let (tools, mut pick) = sheet.picking(filter);
        let ids = tools.asked(&mut pick);
        if ids.is_empty() {
            return Err(format!("Select what to {}", if cut { "cut" } else { "copy" }));
        }
        // As in KiCad one locked item keeps all from being cut, before anything is copied, also when it is only
        // under the cursor.
        if spared {
            for id in &ids {
                if sheet.doc.kind(*id)?.1 {
                    return Err("Nothing was cut, as some of it is locked. L unlocks it".into());
                }
            }
        }
        // Held by the cursor when that is among the items, else by their middle.
        let area = sheet.bounds_of(&ids).unwrap_or_default();
        let inside = |p: &XY| p[0] >= area[0] && p[0] <= area[2] && p[1] >= area[1] && p[1] <= area[3];
        let middle = [(area[0] + area[2]) / 2., (area[1] + area[3]) / 2.];
        let from = by.unwrap_or_else(|| sheet.view.snap(sheet.view.cursor.filter(inside).unwrap_or(middle)));
        let text = sheet.doc.copy_out(&ids, from)?;
        // As in KiCad a pad is copied and stays in its footprint.
        let (pads, others): (Vec<u64>, Vec<u64>) = ids.iter().partition(|id| is_pad(**id));
        let ids = match cut {
            true if pads.is_empty() => sheet.doc.cut_ids(&text, &ids)?,
            true if others.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                sheet.tools.selection.clear();
                self.message = Some(format!("Copied {}. A pad cannot be cut out of its footprint", count(pads.len())));
                return Ok(());
            }
            true => {
                let theirs = sheet.doc.copy_out(&others, from)?;
                sheet.doc.cut_ids(&theirs, &others)?
            }
            false => ids,
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        if cut {
            sheet.tools.selection.clear();
            self.apply(&[Edit::Delete { ids: ids.clone() }])?;
        }
        self.message = Some(format!("{} {}", if cut { "Cut" } else { "Copied" }, count(ids.len())));
        Ok(())
    }
    /// The words of what is chosen, for other programs.
    pub(super) fn copy_text(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let (sheet, filter) = self.picked()?;
        let _turn = sheet.doc.turn()?;
        let (tools, mut pick) = sheet.picking(filter);
        let ids = tools.asked(&mut pick);
        if ids.is_empty() {
            return Err("Select what to copy".into());
        }
        cx.write_to_clipboard(ClipboardItem::new_string(sheet.doc.said(&ids)?));
        self.message = Some("Copied as text".into());
        Ok(())
    }
    /// What is on the clipboard follows the cursor until a click.
    /// When table cells are selected and the clipboard holds a table, paste directly into the cells
    /// (matching KiCad 17.4 `pcb_control.cpp:1130` and `sch_editor_control.cpp:2589`).
    pub(super) fn paste(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let text = cx.read_from_clipboard().and_then(|c| c.text()).ok_or("The clipboard is empty")?;
        if let Ok(sheet) = self.sheet() {
            let sel: Vec<u64> = sheet.tools.selection.iter().copied().collect();
            if sel.iter().any(|id| crate::engine::is_table_cell(*id)) {
                if sheet.doc.paste_into_table_cells(&sel, &text)? {
                    let mode = self.mode();
                    self.refresh(mode)?;
                    self.message = Some("Pasted into table cells".into());
                    return Ok(());
                }
            }
        }
        self.hold_clip(text)
    }
    /// A new table made from the board, of the kind `kind`, hangs on the pointer until it is put down.
    pub(super) fn hold_table(&mut self, kind: &str, name: &str) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Open a board first".into());
        }
        let sheet = self.sheet()?;
        let (text, layer) = sheet.doc.new_drawing(kind, &sheet.tools.layer)?;
        self.hold_clip(text)?;
        self.message = Some(format!("Click where the {name} goes on {layer}"));
        Ok(())
    }
    /// A map belongs to the whole board, so there is no place to click.
    pub(super) fn add_drill_map(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Open a board first".into());
        }
        let sheet = self.sheet()?;
        let (text, layer) = sheet.doc.new_drawing("drill_map", &sheet.tools.layer)?;
        self.apply(&[Edit::Paste { text, from: [0.; 2], to: [0.; 2], numbers: None }])?;
        self.message = Some(format!("The drill map is on {layer}. Move it aside or change it under Properties"));
        Ok(())
    }
    /// Asks for a picture's file. Without a file chooser its name is typed in.
    pub(super) fn ask_picture(&mut self, cx: &mut Context<Self>) -> Result<(), String> {
        let path = self.sheet()?.doc.path().to_owned();
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Place".into()) };
        let answer = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let chosen = match answer.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                Ok(Ok(None)) => return,
                _ => None,
            };
            let _ = this.update(cx, |this, cx| {
                // Another document may have come up meanwhile.
                if this.sheet().is_ok_and(|s| s.doc.path() == path) {
                    match chosen {
                        Some(file) => {
                            if let Err(e) = this.hold_picture(&file) {
                                this.message = Some(e);
                            }
                        }
                        None => this.ask(Ask::Picture, ""),
                    }
                    cx.notify();
                }
            });
        })
        .detach();
        Ok(())
    }
    /// The picture follows the cursor until a click.
    pub(super) fn hold_picture(&mut self, file: &std::path::Path) -> Result<(), String> {
        const MOST: u64 = 32 << 20;
        let size = std::fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?.len();
        if size > MOST {
            return Err("Pictures can be up to 32 MB, as all of it goes into the design's file".into());
        }
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        let board = self.mode() == EditorMode::Pcb;
        let sheet = self.sheet()?;
        let board_ctx = if board {
            Some((sheet.doc.section("layers")?, sheet.doc.board_version()?))
        } else {
            None
        };
        let text = crate::engine::picture_clip(
            &bytes,
            board_ctx.as_ref().map(|(l, v)| (l, sheet.tools.layer.as_str(), *v)),
        )?;
        self.hold_clip(text)
    }
    pub(super) fn hold_clip(&mut self, text: String) -> Result<(), String> {
        let board = self.mode() == EditorMode::Pcb;
        let text = if !board && !self.auto_annotate {
            let existing = self.active_project_references()?;
            crate::engine::clear_taken_for_sheet(&text, &existing)?
        } else {
            text
        };
        self.hold_clip_prepared(text)
    }
    /// Active project's live instance references across the active hierarchy tree, ignoring stale
    /// base `(property "Reference" ...)` values on shared sheets and foreign projects.
    fn active_project_references(&mut self) -> Result<std::collections::HashSet<String>, String> {
        let sheets = self.sheets_now()?;
        if let Some(tree) = self.hierarchy.tree.as_ref() {
            let project = tree
                .root_file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_owned();
            let instances: Vec<(PathBuf, String)> = tree
                .nodes
                .iter()
                .map(|n| (n.file.clone(), tree.kicad_instance_path(n)))
                .collect();
            return Ok(project_instance_references(&sheets, &project, &instances));
        }
        let path = self.sheet()?.doc.path().to_owned();
        let project = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_owned();
        let root_path = sheets
            .iter()
            .find(|(f, _)| is_file(f, &path))
            .and_then(|(_, s)| s.get("uuid").map(|u| format!("/{}", u.arg(0))))
            .unwrap_or_else(|| "/".to_owned());
        Ok(project_instance_references(&sheets, &project, &[(path, root_path)]))
    }
    pub(super) fn hold_clip_prepared(&mut self, text: String) -> Result<(), String> {
        self.hold_clip_with_anchor(text, None)
    }

    pub(super) fn hold_clip_with_anchor(
        &mut self,
        text: String,
        explicit_anchor: Option<[f64; 2]>,
    ) -> Result<(), String> {
        // Any new clip (Ctrl+V, Import Sheet, etc.) replaces any previously carried design block.
        self.design_blocks.placing_block = None;
        self.design_blocks.rearm_repeat = None;
        self.design_blocks.place_gen = self.design_blocks.place_gen.wrapping_add(1);
        let board = self.mode() == EditorMode::Pcb;
        let sheet = self.sheet()?;
        let text = if board {
            // Before it is drawn, so that it goes down as it looks. As it is, it could mean something else here.
            crate::editors::board_format::fitted(text, sheet.doc.board_version()?)?.0
        } else {
            text
        };
        let clip = crate::engine::glimpse(&text, board)?;
        let area = clip.shapes.iter().map(|i| i.bounds()).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
        // A board's clipboard has its origin where it is held; a sheet's has the items where they were.
        // Design blocks use the EXACT `designBlockAnchor` as `from` (not snapped), so moving it onto
        // the snapped cursor lands the anchor cleanly on the grid (matching KiCad 17.4).
        let from = match explicit_anchor {
            Some(a) if !board => a,
            _ => match area {
                Some([x, y, r, b]) if !board => sheet.view.snap([(x + r) / 2., (y + b) / 2.]),
                _ => [0.; 2],
            },
        };
        let mut shapes = clip.shapes;
        sheet.pasting = None;
        if !board {
            // Numbered as they will be, as in KiCad. Whatever stands in the way is told when it is put down.
            let edit = Edit::Paste { text: text.clone(), from, to: from, numbers: None };
            if let Ok([edit]) = self.numbered(&[edit]).as_deref() {
                let sheet = self.sheet()?;
                shapes = sheet.doc.ghost(std::slice::from_ref(edit)).unwrap_or(shapes);
                sheet.pasting = Some(edit.clone());
            }
        }
        self.sheet()?.tools.hold(text, shapes, from);
        // Clear any pending two-point placement (e.g. microwave inductor repeat or 1st-click preview)
        // so the placement click goes straight to Phase::Paste.
        self.drop_origin();
        self.message = None;
        Ok(())
    }
    /// Pasted and new symbols on a sheet with the references that the whole project has.
    pub(super) fn numbered<'a>(&mut self, edits: &'a [Edit]) -> Result<Cow<'a, [Edit]>, String> {
        let Some(numbering) = self.numbering(edits)? else { return Ok(edits.into()) };
        let mut edits = edits.to_vec();
        numbering.fill(&mut edits)?;
        Ok(edits.into())
    }
    /// What these edits are to be numbered by, if they are.
    pub(super) fn numbering(&mut self, edits: &[Edit]) -> Result<Option<Numbering>, String> {
        let open = |e: &Edit| matches!(e, Edit::Paste { numbers: None, .. } | Edit::Duplicate { numbers: None, .. } | Edit::PlaceSymbol { numbers: None, .. } | Edit::Sheet { .. } | Edit::SheetFromDesignBlock { .. });
        if self.mode() != EditorMode::Schematic || !edits.iter().any(open) {
            return Ok(None);
        }
        self.take_in_sheets()?;
        let (file, pages) = (self.sheet()?.doc.path().to_owned(), self.pages());
        let tree = self.hierarchy.tree.clone().ok_or("Open a schematic first")?;
        Ok(Some(Numbering { tree, file, pages, power_only: !self.auto_annotate }))
    }
    /// How the project numbers new symbols on this sheet, as Annotate was last set for it.
    pub(super) fn numbers_with_parts(&mut self, taken: Vec<String>, parts: Vec<(String, String, String, u32)>) -> Option<crate::editors::tools::Numbers> {
        let (file, tree) = (self.sheet().ok()?.doc.path().to_owned(), self.hierarchy.tree.as_ref()?);
        Some(numbers(tree, &file, &self.numbering_rules(), taken, parts, !self.auto_annotate))
    }
    pub(super) fn numbering_rules(&self) -> Rules {
        Rules::read(self.hierarchy.tree.as_ref().map(|t| t.root_file.as_path()))
    }
}

/// How what is new on a sheet fits in with the numbers of the project. Any thread can find that out.
pub(super) struct Numbering {
    tree: HierarchyTree,
    file: PathBuf,
    pages: Vec<String>,
    power_only: bool,
}
impl Numbering {
    /// Gives the edits the numbers that the sheets leave, as these are now.
    pub(super) fn fill(&self, edits: &mut [Edit]) -> Result<(), String> {
        let mut sheets = vec![];
        for file in self.tree.unique_files() {
            let sheet = sexpr::parse(&crate::engine::text_of(&file)?).map_err(|e| format!("{}: {e:?}", file.display()))?;
            sheets.push((file, sheet));
        }
        let all: Vec<String> = sheets.iter().flat_map(|(_, sheet)| crate::engine::references(sheet)).collect();
        let parts: Vec<(String, String, String, u32)> = sheets.iter().flat_map(|(_, sheet)| crate::engine::part_units(sheet)).collect();
        let rules = Rules::read(Some(&self.tree.root_file));
        let suffixes = rules.next_suffix.then(|| crate::engine::Suffixes::read(&sheets, &self.tree, &self.file, rules.shared));
        let of = |power_only| numbers(&self.tree, &self.file, &rules, all.clone(), parts.clone(), power_only);
        for e in edits {
            match e {
                // Paste clips already encode Keep/Clear via `(references_as_written yes)`, so explicit
                // Paste Special `Unique` must still number even when `auto_annotate` is off.
                Edit::Paste { numbers: numbers @ None, .. } => *numbers = Some(of(false)),
                // Duplicate and PlaceSymbol honor `auto_annotate` via `power_only`: when off,
                // ordinary symbols clear to `R?` while power / `#`-prefixed symbols still number.
                Edit::Duplicate { numbers: numbers @ None, .. }
                | Edit::PlaceSymbol { numbers: numbers @ None, .. } => *numbers = Some(of(self.power_only)),
                Edit::Sheet { pages, .. } | Edit::SheetFromDesignBlock { pages, .. } if pages.is_empty() => pages.clone_from(&self.pages),
                _ => {}
            }
            if let Edit::Paste { numbers: Some(n), .. } | Edit::Duplicate { numbers: Some(n), .. } = e {
                n.suffixes.clone_from(&suffixes);
            }
        }
        Ok(())
    }
}
fn numbers(tree: &HierarchyTree, file: &Path, rules: &Rules, taken: Vec<String>, parts: Vec<(String, String, String, u32)>, power_only: bool) -> crate::editors::tools::Numbers {
    let copies = tree.in_page_order().into_iter().enumerate().filter(|(_, n)| is_file(&n.file, file));
    let copies = copies.map(|(i, n)| (tree.kicad_instance_path(n), rules.after(i).unwrap_or(rules.start))).collect();
    crate::editors::tools::Numbers {
        taken,
        parts,
        copies,
        by_page: rules.by.is_some(),
        shared: rules.shared,
        power_only,
        sort_by_y: rules.sort_by_y,
        suffixes: None,
    }
}

fn project_instance_references(
    sheets: &[(PathBuf, crate::editors::sexpr::Sexpr)],
    project: &str,
    instances: &[(PathBuf, String)],
) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for (file, inst_path) in instances {
        let Some((_, sheet)) = sheets.iter().find(|(f, _)| is_file(f, file)) else {
            continue;
        };
        for sym in sheet.all("symbol") {
            if let Some((r, _)) = crate::engine::reference_unit(sym, project, Some(inst_path)) {
                if !r.is_empty() {
                    out.insert(r);
                }
            } else if sym.get("instances").is_none()
                && let Some(prop) = sym.all("property").find(|p| p.arg(0) == "Reference")
            {
                let r = prop.arg(1);
                if !r.is_empty() {
                    out.insert(r);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod auto_annotate_clipboard_tests {
    use super::*;
    use crate::editors::sexpr;
    use core::prelude::v1::test;

    #[test]
    fn project_instance_references_ignores_stale_base_and_foreign_project() {
        let child = sexpr::parse(
            r#"(kicad_sch
  (symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000010")
    (property "Reference" "R17" (at 10 10 0))
    (instances
      (project "cur"
        (path "/root/A" (reference "R101") (unit 1))
        (path "/root/B" (reference "R201") (unit 1))
      )
      (project "other"
        (path "/root/A" (reference "R17") (unit 1))
      )
    )
  )
)"#,
        )
        .unwrap();
        let sheets = vec![(PathBuf::from("child.kicad_sch"), child)];
        let live = project_instance_references(
            &sheets,
            "cur",
            &[
                (PathBuf::from("child.kicad_sch"), "/root/A/".into()),
                (PathBuf::from("child.kicad_sch"), "/root/B".into()),
            ],
        );
        assert_eq!(live, ["R101".to_owned(), "R201".to_owned()].into_iter().collect());
        assert!(!live.contains("R17"), "stale base R17 and foreign project R17 must not count as live");

        // Cut R17 pasted back into the sheet must keep R17 in both property and instance path!
        let clip = r#"(symbol (lib_id "Device:R") (at 20 20 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000020")
  (property "Reference" "R17" (at 20 20 0))
  (instances (project "cur" (path "/root" (reference "R17") (unit 1))))
)"#;
        let pasted = crate::engine::clear_taken_for_sheet(clip, &live).unwrap();
        assert!(pasted.contains(r#"(property "Reference" "R17""#));
        assert!(pasted.contains(r#"(reference "R17")"#));

        // Save As case: only `(project "cur" ...)` stored, queried as `"renamed"`.
        let renamed_child = sexpr::parse(
            r#"(kicad_sch
  (symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (uuid "00000000-0000-0000-0000-000000000010")
    (property "Reference" "R17" (at 10 10 0))
    (instances
      (project "cur"
        (path "/root/A" (reference "R101") (unit 1))
      )
    )
  )
)"#,
        )
        .unwrap();
        let renamed_live = project_instance_references(
            &[(PathBuf::from("child.kicad_sch"), renamed_child)],
            "renamed",
            &[(PathBuf::from("child.kicad_sch"), "/root/A".into())],
        );
        assert_eq!(renamed_live, ["R101".to_owned()].into_iter().collect());
    }
}
