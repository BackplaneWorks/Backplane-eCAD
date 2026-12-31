//! Docked Design Blocks side panel (Steps 1a–1b: async background library browser,
//! real-engine canvas preview, Properties/Rename dialog, and safe Delete confirmation).

use super::{
    design_block_io::{BlockPreview, DesignBlockCatalog, DesignBlockEntry},
    design_block_write::{BlockStamp, EditBlockRequest, load_fresh_with_stamp},
    editing::Editing,
};
use crate::{canvas, theme::Theme, ui::toolbar::EditorMode};
use gpui::{UniformListScrollHandle, Window, div, prelude::*, px, rgba, rgb, uniform_list};
use std::{
    collections::HashSet,
    path::PathBuf,
    rc::Rc,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PreviewHalf {
    #[default]
    Auto,
    Schematic,
    Board,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PanelRow {
    Library {
        name: String,
        count: usize,
        expanded: bool,
        missing: bool,
        error: Option<String>,
    },
    Block {
        lib: String,
        name: String,
        has_sch: bool,
        has_pcb: bool,
        symlinked: bool,
        has_meta_error: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockPropFocus {
    Name,
    Keywords,
    Description,
    FieldKey(usize),
    FieldValue(usize),
}

#[derive(Clone, Debug)]
pub struct BlockPropertiesDialog {
    pub lib_dir: PathBuf,
    pub entry: DesignBlockEntry,
    pub stamp: BlockStamp,
    pub name: String,
    pub description: String,
    pub keywords: String,
    pub fields: Vec<(String, String)>,
    pub focus: BlockPropFocus,
    pub replace_damaged: bool,
    pub allow_overwrite: bool,
    pub needs_overwrite_confirm: bool,
    pub overwrite_target_name: Option<String>,
    pub external_conflict: bool,
    pub busy: bool,
    pub error: Option<String>,
}

impl BlockPropertiesDialog {
    /// Open from a fresh disk read verified by before/after stamps (never from a stale list).
    pub fn open_fresh(lib_dir: PathBuf, entry: &DesignBlockEntry) -> Result<Self, String> {
        let (fresh, stamp) = load_fresh_with_stamp(entry)?;
        let name = fresh.name.clone();
        let description = fresh.description.clone();
        let keywords = fresh.keywords.clone();
        let fields = fresh.fields.clone();
        Ok(Self {
            lib_dir,
            entry: fresh,
            stamp,
            name,
            description,
            keywords,
            fields,
            focus: BlockPropFocus::Name,
            replace_damaged: false,
            allow_overwrite: false,
            needs_overwrite_confirm: false,
            overwrite_target_name: None,
            external_conflict: false,
            busy: false,
            error: None,
        })
    }

    pub fn reload_from_disk(&mut self) {
        match load_fresh_with_stamp(&self.entry) {
            Ok((fresh, stamp)) => {
                self.stamp = stamp;
                self.name = fresh.name.clone();
                self.description = fresh.description.clone();
                self.keywords = fresh.keywords.clone();
                self.fields = fresh.fields.clone();
                self.entry = fresh;
                self.replace_damaged = false;
                self.allow_overwrite = false;
                self.needs_overwrite_confirm = false;
                self.overwrite_target_name = None;
                self.external_conflict = false;
                self.busy = false;
                self.error = None;
            }
            Err(e) => {
                self.error = Some(e);
            }
        }
    }

    pub fn to_request(&self) -> EditBlockRequest {
        EditBlockRequest {
            new_name: self.name.clone(),
            description: self.description.clone(),
            keywords: self.keywords.clone(),
            fields: self.fields.clone(),
            allow_overwrite: self.allow_overwrite
                && self.overwrite_target_name.as_deref() == Some(self.name.as_str()),
            replace_damaged: self.replace_damaged,
        }
    }

    pub fn is_renaming(&self) -> bool {
        self.name != self.entry.name
    }

    fn focused_string_mut(&mut self) -> Option<&mut String> {
        match self.focus {
            BlockPropFocus::Name => Some(&mut self.name),
            BlockPropFocus::Keywords => Some(&mut self.keywords),
            BlockPropFocus::Description => Some(&mut self.description),
            BlockPropFocus::FieldKey(i) => self.fields.get_mut(i).map(|(k, _)| k),
            BlockPropFocus::FieldValue(i) => self.fields.get_mut(i).map(|(_, v)| v),
        }
    }

    fn focus_order(&self) -> Vec<BlockPropFocus> {
        let mut order = vec![
            BlockPropFocus::Name,
            BlockPropFocus::Keywords,
            BlockPropFocus::Description,
        ];
        for i in 0..self.fields.len() {
            order.push(BlockPropFocus::FieldKey(i));
            order.push(BlockPropFocus::FieldValue(i));
        }
        order
    }

    pub fn step_focus(&mut self, backward: bool) {
        let order = self.focus_order();
        let cur = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = if backward {
            if cur == 0 { order.len() - 1 } else { cur - 1 }
        } else {
            (cur + 1) % order.len()
        };
        self.focus = order[next];
    }

    /// Handle a key press inside the Properties dialog. Returns `Some(true)` to save,
    /// `Some(false)` to cancel, or `None` to keep editing.
    pub fn key(&mut self, key: &str, shift: bool, typed: Option<&str>) -> Option<bool> {
        if self.busy {
            return None;
        }
        match key {
            "escape" => return Some(false),
            "enter" => return Some(true),
            "tab" => {
                self.step_focus(shift);
                return None;
            }
            "backspace" => {
                if let Some(s) = self.focused_string_mut() {
                    s.pop();
                    if self.focus == BlockPropFocus::Name {
                        self.needs_overwrite_confirm = false;
                        self.allow_overwrite = false;
                        self.overwrite_target_name = None;
                    }
                    self.error = None;
                }
                return None;
            }
            _ => {
                if let Some(t) = typed {
                    if !t.is_empty() && !t.chars().any(char::is_control) {
                        if let Some(s) = self.focused_string_mut() {
                            s.push_str(t);
                            if self.focus == BlockPropFocus::Name {
                                self.needs_overwrite_confirm = false;
                                self.allow_overwrite = false;
                                self.overwrite_target_name = None;
                            }
                            self.error = None;
                        }
                    }
                }
                None
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct BlockDeleteDialog {
    pub lib_dir: PathBuf,
    pub entry: DesignBlockEntry,
    pub busy: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockSheetFocus {
    Name,
    File,
}

/// 3-choice prompt shown inside `BlockSheetDialog` when the chosen sheet file already exists
/// on disk or in the hierarchy (KiCad 17.4 Link question + deliberate "Use a new file" option).
#[derive(Clone, Debug)]
pub struct ExistingSheetPrompt {
    pub display_file: String,
    pub suggested_new_file: String,
}

/// Confirmation prompt shown inside `BlockSheetDialog` when placing or linking a sheet whose
/// descendant `Sheetfile`s cannot be found or parsed at the destination (KiCad 17.4
/// "The entire schematic could not be loaded..." warning: Cancel is default, or Use partial schematic).
#[derive(Clone, Debug)]
pub struct MissingSubsheetsPrompt {
    pub link_existing: bool,
    pub missing_files: Vec<String>,
}

/// Pending content-mode design-block placement paused on the shared missing-subsheets warning
/// (before hanging the clip on the pointer). Cancel is default (Escape / Enter); "Use partial
/// schematic" proceeds to carry the block on the cursor.
#[derive(Clone, Debug)]
pub struct PendingContentMissingDialog {
    pub entry: DesignBlockEntry,
    pub name: String,
    pub path: PathBuf,
    pub clip: String,
    pub anchor: [f64; 2],
    pub linked_sheets: usize,
    pub missing_direct_sheets: usize,
    pub left: Vec<String>,
    pub group_skipped_old_format: bool,
    pub missing_files: Vec<String>,
}

impl PendingContentMissingDialog {
    pub fn key(&self, key: &str) -> Option<DesignBlockPanelAction> {
        match key {
            "escape" | "enter" => Some(DesignBlockPanelAction::ContentMissingCancel),
            _ => None,
        }
    }
}

/// Sheet Properties dialog opened after drawing the sheet box for a Design Block (Step 2b).
/// Nothing is written to disk or the schematic until the user confirms.
#[derive(Clone, Debug)]
pub struct BlockSheetDialog {
    pub entry: DesignBlockEntry,
    pub corner: [f64; 2],
    pub size: [f64; 2],
    pub sheet_name: String,
    pub sheet_file: String,
    pub focus: BlockSheetFocus,
    pub existing_prompt: Option<ExistingSheetPrompt>,
    pub missing_subsheets_prompt: Option<MissingSubsheetsPrompt>,
    pub error: Option<String>,
}

impl BlockSheetDialog {
    fn focused_string_mut(&mut self) -> &mut String {
        match self.focus {
            BlockSheetFocus::Name => &mut self.sheet_name,
            BlockSheetFocus::File => &mut self.sheet_file,
        }
    }

    /// Handle a key event while the dialog is open.
    /// Returns `Some(action)` when the key triggers an explicit action.
    pub fn key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        shift: bool,
    ) -> Option<DesignBlockPanelAction> {
        if self.missing_subsheets_prompt.is_some() {
            return match key {
                "escape" | "enter" => Some(DesignBlockPanelAction::SheetMissingCancel),
                _ => None,
            };
        }
        if self.existing_prompt.is_some() {
            return match key {
                "escape" => Some(DesignBlockPanelAction::SheetExistingBack),
                "enter" => Some(DesignBlockPanelAction::SheetLinkExisting),
                _ => None,
            };
        }
        match key {
            "escape" => Some(DesignBlockPanelAction::SheetCancel),
            "enter" => Some(DesignBlockPanelAction::SheetConfirm),
            "tab" => {
                let _ = shift;
                self.focus = match self.focus {
                    BlockSheetFocus::Name => BlockSheetFocus::File,
                    BlockSheetFocus::File => BlockSheetFocus::Name,
                };
                None
            }
            "backspace" => {
                self.focused_string_mut().pop();
                self.error = None;
                None
            }
            _ => {
                if let Some(t) = typed
                    && !t.is_empty()
                    && !t.chars().any(char::is_control)
                {
                    self.focused_string_mut().push_str(t);
                    self.error = None;
                }
                None
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum SaveBlockSource {
    /// Step 3a: Save/Update from the currently active schematic sheet.
    ActiveSheet {
        path: PathBuf,
        copy: Option<String>,
    },
    /// Step 3b (single-sheet selection): Save/Update from a selected `(sheet ...)` symbol.
    SelectedSheet {
        parent_path: PathBuf,
        parent_copy: Option<String>,
        sheet_uuid: String,
        child_path: PathBuf,
    },
    /// Step 3b: Save/Update from selected items on the active sheet.
    Selection {
        path: PathBuf,
        copy: Option<String>,
        selected_uuids: Vec<String>,
        /// For Update from Selection: true = skip Properties dialog (overwrite prompt only,
        /// matching KiCad 17.4 `UpdateDesignBlockFromSelection`).
        skip_properties: bool,
    },
    /// Step 4b: Save/Update from the currently active PCB board.
    ActiveBoard {
        path: PathBuf,
        /// For Update from Board: true = skip Properties dialog (overwrite prompt only,
        /// matching KiCad 17.4 `UpdateDesignBlockFromBoard`).
        skip_properties: bool,
    },
    /// Step 4b: Save/Update from selected items on the active PCB board.
    BoardSelection {
        path: PathBuf,
        selected_uuids: Vec<String>,
        entered_group_uuid: Option<String>,
        dropped_child_descriptions: Vec<String>,
        /// For Update from Selection: true = skip Properties dialog (overwrite prompt only,
        /// matching KiCad 17.4 `UpdateDesignBlockFromSelection`).
        skip_properties: bool,
    },
}

impl SaveBlockSource {
    pub fn is_board(&self) -> bool {
        matches!(self, Self::ActiveBoard { .. } | Self::BoardSelection { .. })
    }

    pub fn skip_properties(&self) -> bool {
        matches!(
            self,
            Self::Selection { skip_properties: true, .. }
                | Self::ActiveBoard { skip_properties: true, .. }
                | Self::BoardSelection { skip_properties: true, .. }
        )
    }
}

#[derive(Clone, Debug)]
pub struct BlockSaveSheetDialog {
    pub is_update: bool,
    pub lib_dir: PathBuf,
    pub lib_name: String,
    pub name: String,
    pub description: String,
    pub keywords: String,
    pub fields: Vec<(String, String)>,
    /// Source of the schematic content; re-read fresh right before writing.
    pub source: SaveBlockSource,
    pub focus: BlockPropFocus,
    /// For `is_update == true`: if the block already has a `.kicad_sch`, this prompt is shown
    /// FIRST (before Properties). For `is_update == false` (Save Sheet): shown AFTER Properties
    /// if `<lib>:<name>` already exists on disk.
    pub overwrite_prompt: Option<String>,
    pub allow_overwrite: bool,
    pub expected_stamp: Option<BlockStamp>,
    pub damaged_meta: bool,
    pub replace_damaged: bool,
    pub external_conflict: bool,
    pub busy: bool,
    /// C1d: missing or unreadable sub-sheets detected before saving a selection block.
    /// Shown with the shared `render_missing_subsheets_box` (Cancel as default).
    pub missing_subsheets: Option<Vec<String>>,
    /// C1d: missing sub-sheet names explicitly accepted via "Use partial schematic" on this dialog.
    /// A newly missing name not in this set asks again.
    pub accepted_missing_subsheets: std::collections::BTreeSet<String>,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

impl BlockSaveSheetDialog {
    pub fn has_unaccepted_missing(&self, missing: &[String]) -> bool {
        missing
            .iter()
            .any(|m| !self.accepted_missing_subsheets.contains(m))
    }

    fn focused_string_mut(&mut self) -> Option<&mut String> {
        match self.focus {
            BlockPropFocus::Name if !self.is_update => Some(&mut self.name),
            BlockPropFocus::Name => None,
            BlockPropFocus::Keywords => Some(&mut self.keywords),
            BlockPropFocus::Description => Some(&mut self.description),
            BlockPropFocus::FieldKey(i) => self.fields.get_mut(i).map(|(k, _)| k),
            BlockPropFocus::FieldValue(i) => self.fields.get_mut(i).map(|(_, v)| v),
        }
    }

    fn focus_order(&self) -> Vec<BlockPropFocus> {
        let mut order = Vec::new();
        if !self.is_update {
            order.push(BlockPropFocus::Name);
        }
        order.push(BlockPropFocus::Keywords);
        order.push(BlockPropFocus::Description);
        for i in 0..self.fields.len() {
            order.push(BlockPropFocus::FieldKey(i));
            order.push(BlockPropFocus::FieldValue(i));
        }
        order
    }

    pub fn step_focus(&mut self, backward: bool) {
        let order = self.focus_order();
        if order.is_empty() {
            return;
        }
        let cur = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = if backward {
            (cur + order.len() - 1) % order.len()
        } else {
            (cur + 1) % order.len()
        };
        self.focus = order[next];
    }

    pub fn key(
        &mut self,
        key: &str,
        typed: Option<&str>,
        shift: bool,
    ) -> Option<DesignBlockPanelAction> {
        if self.busy {
            return None;
        }
        if self.missing_subsheets.is_some() {
            return match key {
                "escape" | "enter" => Some(DesignBlockPanelAction::SaveSheetCancelMissing),
                _ => None,
            };
        }
        if self.overwrite_prompt.is_some() {
            return match key {
                "escape" => Some(DesignBlockPanelAction::SaveSheetCancel),
                "enter" => Some(DesignBlockPanelAction::SaveSheetConfirmOverwrite),
                _ => None,
            };
        }
        match key {
            "escape" => Some(DesignBlockPanelAction::SaveSheetCancel),
            "enter" => Some(DesignBlockPanelAction::SaveSheetSubmit),
            "tab" => {
                self.step_focus(shift);
                None
            }
            "backspace" => {
                if let Some(s) = self.focused_string_mut() {
                    s.pop();
                    if self.focus == BlockPropFocus::Name {
                        self.allow_overwrite = false;
                        self.expected_stamp = None;
                    }
                    self.error = None;
                }
                None
            }
            _ => {
                if let Some(t) = typed
                    && !t.is_empty()
                    && !t.chars().any(char::is_control)
                    && let Some(s) = self.focused_string_mut()
                {
                    s.push_str(t);
                    if self.focus == BlockPropFocus::Name {
                        self.allow_overwrite = false;
                        self.expected_stamp = None;
                    }
                    self.error = None;
                }
                None
            }
        }
    }
}

#[derive(Clone, Debug)]
pub enum DesignBlockPanelAction {
    Close,
    Refresh,
    ToggleLib(String),
    Select(String, String),
    SetPreviewHalf(PreviewHalf),
    FocusSearch(bool),
    ClearSearch,
    DismissError,
    OpenProperties,
    OpenDelete,
    PropsFocus(BlockPropFocus),
    PropsAddField,
    PropsRemoveField(usize),
    PropsToggleReplaceDamaged,
    PropsToggleAllowOverwrite,
    PropsReload,
    PropsSave,
    PropsCancel,
    DeleteConfirm,
    DeleteCancel,
    SheetFocus(BlockSheetFocus),
    SheetConfirm,
    SheetCancel,
    SheetLinkExisting,
    SheetUseNewFile,
    SheetExistingBack,
    SheetMissingProceed,
    SheetMissingCancel,
    ContentMissingProceed,
    ContentMissingCancel,
    SaveSheet,
    UpdateFromSheet,
    SaveSelection,
    UpdateFromSelection,
    SaveSheetFocus(BlockPropFocus),
    SaveSheetAddField,
    SaveSheetRemoveField(usize),
    SaveSheetToggleReplaceDamaged,
    SaveSheetReload,
    SaveSheetConfirmOverwrite,
    SaveSheetCancelMissing,
    SaveSheetProceedMissing,
    SaveSheetSubmit,
    SaveSheetCancel,
    PlaceSelected,
    ToggleRepeated,
    ToggleAsGroup,
    ToggleAsSheet,
    ToggleKeepAnnotations,
    CancelApplyLayout,
    CloseApplySummary,
}

/// Progress modal shown while Apply Design Block Layout processes >1 group in the background.
#[derive(Clone, Debug)]
pub struct ApplyProgressDialog {
    pub progress_current: Arc<AtomicUsize>,
    pub total: usize,
    pub cancel_flag: Arc<AtomicBool>,
}

impl ApplyProgressDialog {
    pub fn new(total: usize, cancel_flag: Arc<AtomicBool>, progress_current: Arc<AtomicUsize>) -> Self {
        Self {
            progress_current,
            total,
            cancel_flag,
        }
    }

    pub fn current(&self) -> usize {
        self.progress_current
            .load(Ordering::Relaxed)
            .clamp(1, self.total.max(1))
    }
}

/// Summary modal shown after Apply Design Block Layout when >1 group was targeted,
/// any unlinked group was skipped, or any group failed (matching KiCad 17.4 `pcb_control.cpp:1847`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ApplySummaryDialog {
    pub applied: usize,
    pub total: usize,
    pub skipped_no_link: usize,
    /// `(display_group_name, reason)` pairs.
    pub failures: Vec<(String, String)>,
}

pub type DesignBlockPanelCallback = Rc<dyn Fn(DesignBlockPanelAction, &mut Window, &mut gpui::App)>;

pub struct DesignBlockPanelState {
    pub is_open: bool,
    pub catalog: DesignBlockCatalog,
    pub loading_catalog: bool,
    pub catalog_gen: u64,
    pub query: String,
    pub search_focused: bool,
    pub expanded_libs: HashSet<String>,
    pub selected: Option<(String, String)>,
    pub selected_lib: Option<String>,
    pub preview_half: PreviewHalf,
    pub rows: Vec<PanelRow>,
    pub list_scroll: UniformListScrollHandle,
    pub loading_preview: bool,
    pub preview_gen: u64,
    preview_cache: Option<(PathBuf, Result<BlockPreview, String>)>,
    pub panel_error: Option<String>,
    pub properties_dialog: Option<BlockPropertiesDialog>,
    pub delete_dialog: Option<BlockDeleteDialog>,
    /// Active Step 2b sheet-placement dialog (opened after drawing the sheet box).
    pub sheet_dialog: Option<BlockSheetDialog>,
    /// Active content-mode missing-subsheets warning dialog (before hanging a block on the cursor).
    pub content_missing_dialog: Option<PendingContentMissingDialog>,
    /// True while repeating a block whose missing sub-sheets were already accepted via "Use partial schematic".
    pub repeat_allow_partial: bool,
    /// Active Step 3a Save Sheet / Update from Sheet dialog.
    pub save_sheet_dialog: Option<BlockSaveSheetDialog>,
    /// Active Step 5b multi-group Apply Design Block Layout progress modal.
    pub apply_progress: Option<ApplyProgressDialog>,
    /// Active Step 5b Apply Design Block Layout summary modal.
    pub apply_summary: Option<ApplySummaryDialog>,
    /// Generation token for in-flight Apply Design Block Layout background tasks.
    pub apply_gen: u64,
    /// Persistent schematic placement options (mirrors KiCad's `m_DesignBlockChooserPanel`).
    pub repeated_placement: bool,
    pub place_as_group: bool,
    pub place_as_sheet: bool,
    pub keep_annotations: bool,
    /// Active `(entry, exact_clip_text)` currently carried on the cursor (tied to the held clip so
    /// repeat always places the original block and never fires on an unrelated paste).
    pub placing_block: Option<(DesignBlockEntry, String)>,
    /// Active block being drawn as a hierarchical sheet (`Mode::BlockSheet`).
    pub placing_sheet: Option<DesignBlockEntry>,
    /// Set by `commit()` after a placed copy when `repeated_placement` is on; consumed in `alone()`.
    pub rearm_repeat: Option<DesignBlockEntry>,
    /// Generation counter bumped on every new placement or cancel so an in-flight background read
    /// dropped by Escape/Cancel never appears late.
    pub place_gen: u64,
}

impl Default for DesignBlockPanelState {
    fn default() -> Self {
        let kept = Editing::kept();
        Self {
            is_open: false,
            catalog: DesignBlockCatalog::default(),
            loading_catalog: false,
            catalog_gen: 0,
            query: String::new(),
            search_focused: false,
            expanded_libs: HashSet::new(),
            selected: None,
            selected_lib: None,
            preview_half: PreviewHalf::Auto,
            rows: Vec::new(),
            list_scroll: UniformListScrollHandle::new(),
            loading_preview: false,
            preview_gen: 0,
            preview_cache: None,
            panel_error: None,
            properties_dialog: None,
            delete_dialog: None,
            sheet_dialog: None,
            content_missing_dialog: None,
            repeat_allow_partial: false,
            save_sheet_dialog: None,
            apply_progress: None,
            apply_summary: None,
            apply_gen: 0,
            repeated_placement: kept.design_block_repeated,
            place_as_group: kept.design_block_as_group,
            place_as_sheet: kept.design_block_as_sheet,
            keep_annotations: kept.design_block_keep_annotations,
            placing_block: None,
            placing_sheet: None,
            rearm_repeat: None,
            place_gen: 0,
        }
    }
}

impl DesignBlockPanelState {
    /// Start an async catalog load on a background thread; keeps existing rows visible with a
    /// "Loading…" indicator until `finish_refresh` arrives with the matching generation token.
    pub fn begin_refresh(&mut self) -> u64 {
        self.catalog_gen = self.catalog_gen.wrapping_add(1);
        self.loading_catalog = true;
        self.catalog_gen
    }

    /// Apply a completed background catalog load. Drops stale results from superseded refreshes.
    pub fn finish_refresh(
        &mut self,
        ticket: u64,
        catalog: DesignBlockCatalog,
        editor_mode: EditorMode,
    ) -> bool {
        if ticket != self.catalog_gen {
            return false;
        }
        self.loading_catalog = false;
        self.catalog = catalog;
        self.preview_cache = None;
        if self.expanded_libs.is_empty() && self.catalog.libraries.len() <= 8 {
            for lib in &self.catalog.libraries {
                if !lib.missing && !lib.blocks.is_empty() {
                    self.expanded_libs.insert(lib.name.clone());
                }
            }
        }
        if let Some((ref l, ref b)) = self.selected {
            if self.catalog.find(l, b).is_none() {
                self.selected = None;
            }
        }
        if self.selected.is_none() {
            let prefer_pcb = editor_mode == EditorMode::Pcb;
            let best = self
                .catalog
                .libraries
                .iter()
                .find_map(|lib| {
                    lib.blocks
                        .iter()
                        .find(|b| if prefer_pcb { b.has_board() } else { b.has_schematic() })
                        .map(|b| (lib.name.clone(), b.name.clone()))
                })
                .or_else(|| {
                    self.catalog.libraries.iter().find_map(|lib| {
                        lib.blocks
                            .first()
                            .map(|b| (lib.name.clone(), b.name.clone()))
                    })
                });
            if let Some((lib_name, blk_name)) = best {
                self.expanded_libs.insert(lib_name.clone());
                self.selected = Some((lib_name, blk_name));
            }
        }
        self.rebuild_rows();
        true
    }

    pub fn toggle_lib(&mut self, name: &str) {
        self.selected_lib = Some(name.to_string());
        self.selected = None;
        if !self.expanded_libs.remove(name) {
            self.expanded_libs.insert(name.to_string());
        }
        self.rebuild_rows();
    }

    pub fn select(&mut self, lib: String, name: String) {
        self.selected_lib = Some(lib.clone());
        self.selected = Some((lib, name));
        self.preview_half = PreviewHalf::Auto;
    }

    pub fn set_preview_half(&mut self, half: PreviewHalf) {
        self.preview_half = half;
    }

    /// Returns `true` if the selection changed and a new background preview should be spawned.
    pub fn key(&mut self, key: &str, typed: Option<&str>) -> (bool, bool) {
        match key {
            "escape" => {
                if !self.query.is_empty() {
                    self.query.clear();
                    self.rebuild_rows();
                } else {
                    self.search_focused = false;
                }
                (true, false)
            }
            "backspace" => {
                self.query.pop();
                self.rebuild_rows();
                (true, false)
            }
            "down" | "up" => {
                let changed = self.step_selection(key == "down");
                (true, changed)
            }
            "enter" => {
                self.search_focused = false;
                (true, false)
            }
            _ => {
                if let Some(s) = typed {
                    if !s.is_empty() && !s.chars().any(char::is_control) {
                        self.query.push_str(s);
                        self.rebuild_rows();
                        return (true, false);
                    }
                }
                (false, false)
            }
        }
    }

    fn step_selection(&mut self, down: bool) -> bool {
        let blocks: Vec<(String, String)> = self
            .rows
            .iter()
            .filter_map(|r| match r {
                PanelRow::Block { lib, name, .. } => Some((lib.clone(), name.clone())),
                _ => None,
            })
            .collect();
        if blocks.is_empty() {
            return false;
        }
        let next = match self
            .selected
            .as_ref()
            .and_then(|cur| blocks.iter().position(|b| b == cur))
        {
            Some(i) if down => (i + 1).min(blocks.len() - 1),
            Some(i) => i.saturating_sub(1),
            None => 0,
        };
        let target = blocks[next].clone();
        if self.selected.as_ref() == Some(&target) {
            return false;
        }
        self.select(target.0, target.1);
        true
    }

    pub fn rebuild_rows(&mut self) {
        let q = self.query.trim().to_lowercase();
        let searching = !q.is_empty();
        let mut rows = Vec::new();
        for lib in &self.catalog.libraries {
            let matching: Vec<&DesignBlockEntry> =
                lib.blocks.iter().filter(|b| b.matches_query(&q)).collect();
            let lib_name_hit = !searching || lib.name.to_lowercase().contains(&q);
            if searching && matching.is_empty() && !lib_name_hit {
                continue;
            }
            let expanded = searching || self.expanded_libs.contains(&lib.name);
            rows.push(PanelRow::Library {
                name: lib.name.clone(),
                count: if searching {
                    matching.len()
                } else {
                    lib.blocks.len()
                },
                expanded,
                missing: lib.missing,
                error: lib.error.clone(),
            });
            if expanded {
                for b in matching {
                    rows.push(PanelRow::Block {
                        lib: b.lib_name.clone(),
                        name: b.name.clone(),
                        has_sch: b.has_schematic(),
                        has_pcb: b.has_board(),
                        symlinked: b.symlinked,
                        has_meta_error: b.metadata_error.is_some(),
                    });
                }
            }
        }
        self.rows = rows;
    }

    pub fn selected_entry(&self) -> Option<&DesignBlockEntry> {
        let (l, b) = self.selected.as_ref()?;
        self.catalog.find(l, b)
    }

    pub fn active_preview_path(&self, editor_mode: EditorMode) -> Option<(bool, PathBuf)> {
        let entry = self.selected_entry()?;
        let prefer_pcb = match self.preview_half {
            PreviewHalf::Board => true,
            PreviewHalf::Schematic => false,
            PreviewHalf::Auto => editor_mode == EditorMode::Pcb,
        };
        if prefer_pcb {
            if let Some(p) = &entry.board {
                return Some((false, p.clone()));
            }
            if let Some(p) = &entry.schematic {
                return Some((true, p.clone()));
            }
        } else {
            if let Some(p) = &entry.schematic {
                return Some((true, p.clone()));
            }
            if let Some(p) = &entry.board {
                return Some((false, p.clone()));
            }
        }
        None
    }

    /// Prepare a background preview request if the selected block's active half isn't cached yet.
    pub fn begin_preview(&mut self, editor_mode: EditorMode) -> Option<(u64, PathBuf, bool)> {
        let Some((is_sch, path)) = self.active_preview_path(editor_mode) else {
            self.preview_gen = self.preview_gen.wrapping_add(1);
            self.loading_preview = false;
            self.preview_cache = None;
            return None;
        };
        if self.preview_cache.as_ref().is_some_and(|(p, _)| p == &path) {
            self.loading_preview = false;
            return None;
        }
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.loading_preview = true;
        self.preview_cache = None;
        Some((self.preview_gen, path, is_sch))
    }

    /// Apply a completed background preview. Drops stale results from superseded selections.
    pub fn finish_preview(
        &mut self,
        ticket: u64,
        path: PathBuf,
        result: Result<BlockPreview, String>,
    ) -> bool {
        if ticket != self.preview_gen {
            return false;
        }
        self.loading_preview = false;
        self.preview_cache = Some((path, result));
        true
    }

    pub fn current_preview(&self) -> Option<&Result<BlockPreview, String>> {
        self.preview_cache.as_ref().map(|(_, r)| r)
    }

    /// Drop any in-flight or cached preview before renaming or deleting a block so no stale
    /// render or file reference remains open.
    pub fn drop_preview(&mut self) {
        self.preview_gen = self.preview_gen.wrapping_add(1);
        self.loading_preview = false;
        self.preview_cache = None;
    }

    pub fn has_modal(&self) -> bool {
        self.properties_dialog.is_some()
            || self.delete_dialog.is_some()
            || self.sheet_dialog.is_some()
            || self.save_sheet_dialog.is_some()
            || self.apply_progress.is_some()
            || self.apply_summary.is_some()
    }

    /// Start an Apply Design Block Layout run, returning `(ticket, cancel_flag, progress_current)`.
    pub fn begin_apply_layout(
        &mut self,
        total: usize,
    ) -> (u64, Arc<AtomicBool>, Arc<AtomicUsize>) {
        self.apply_gen = self.apply_gen.wrapping_add(1);
        let ticket = self.apply_gen;
        let cancel_flag = Arc::new(AtomicBool::new(false));
        let progress_current = Arc::new(AtomicUsize::new(1));
        if total > 1 {
            self.apply_progress = Some(ApplyProgressDialog::new(
                total,
                cancel_flag.clone(),
                progress_current.clone(),
            ));
        } else {
            self.apply_progress = None;
        }
        (ticket, cancel_flag, progress_current)
    }

    /// Cancel the active Apply Design Block Layout run.
    pub fn cancel_apply_layout(&mut self) {
        if let Some(dlg) = self.apply_progress.take() {
            dlg.cancel_flag.store(true, Ordering::Relaxed);
        }
        self.apply_gen = self.apply_gen.wrapping_add(1);
    }

    /// Complete an Apply Design Block Layout run on the UI thread.
    /// Returns `None` when `ticket` is stale (touching nothing so a newer run's progress dialog
    /// and message stay intact), `Some(false)` when this run was cancelled, and `Some(true)` when
    /// this run is current and should commit.
    pub fn finish_apply_layout(&mut self, ticket: u64, cancelled: bool) -> Option<bool> {
        if ticket != self.apply_gen {
            return None;
        }
        self.apply_progress = None;
        Some(!cancelled)
    }

    pub fn selected_library_dir(&self) -> Option<PathBuf> {
        let (lib_name, _) = self.selected.as_ref()?;
        self.catalog
            .libraries
            .iter()
            .find(|l| &l.name == lib_name)
            .and_then(|l| l.path.clone())
    }

    /// Target `(lib_name, lib_dir)` for Save Sheet / Save Selection:
    /// last clicked library (whether via a library header or a block inside it), else the
    /// selected block's library, else the sole non-missing library.
    pub fn target_library_for_save(&self) -> Option<(String, PathBuf)> {
        if let Some(lib_name) = &self.selected_lib
            && let Some(dir) = self
                .catalog
                .libraries
                .iter()
                .find(|l| &l.name == lib_name && !l.missing)
                .and_then(|l| l.path.clone())
        {
            return Some((lib_name.clone(), dir));
        }
        if let Some((lib_name, _)) = &self.selected
            && let Some(dir) = self
                .catalog
                .libraries
                .iter()
                .find(|l| &l.name == lib_name && !l.missing)
                .and_then(|l| l.path.clone())
        {
            return Some((lib_name.clone(), dir));
        }
        let valid: Vec<_> = self
            .catalog
            .libraries
            .iter()
            .filter(|l| !l.missing && l.path.is_some())
            .collect();
        if valid.len() == 1 {
            return Some((valid[0].name.clone(), valid[0].path.clone().unwrap()));
        }
        None
    }
}

pub fn render_design_block_panel(
    state: &DesignBlockPanelState,
    editor_mode: EditorMode,
    theme: &Theme,
    cb: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let selected = state.selected.clone();
    let selected_lib = state.selected_lib.clone();
    let rows = Rc::new(state.rows.clone());
    let rows_len = rows.len();
    let theme_row = *theme;
    let cb_row = cb.clone();

    let cb_refresh = cb.clone();
    let cb_close = cb.clone();
    let cb_search = cb.clone();
    let cb_clear = cb.clone();

    let title = if state.loading_catalog {
        format!("DESIGN BLOCKS ({}) · Loading…", state.catalog.block_count())
    } else {
        format!("DESIGN BLOCKS ({})", state.catalog.block_count())
    };

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(theme.line())
        .child(div().text_size(px(11.)).text_color(theme.text()).child(title))
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .id("db-refresh")
                        .px_1()
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(theme.dim())
                        .hover(|s| s.text_color(theme.text()))
                        .on_click(move |_, w, cx| cb_refresh(DesignBlockPanelAction::Refresh, w, cx))
                        .child("↻"),
                )
                .child(
                    div()
                        .id("db-close")
                        .px_1()
                        .cursor_pointer()
                        .text_size(px(11.))
                        .text_color(theme.dim())
                        .hover(|s| s.text_color(theme.text()))
                        .on_click(move |_, w, cx| cb_close(DesignBlockPanelAction::Close, w, cx))
                        .child("×"),
                ),
        );

    let search_bar = div()
        .id("db-search-box")
        .flex()
        .items_center()
        .justify_between()
        .mx_2()
        .my_1()
        .px_2()
        .py(px(3.))
        .bg(theme.bg())
        .border_1()
        .border_color(if state.search_focused {
            theme.accent()
        } else {
            theme.line()
        })
        .cursor_text()
        .on_click(move |_, w, cx| cb_search(DesignBlockPanelAction::FocusSearch(true), w, cx))
        .child(
            div()
                .text_size(px(11.))
                .text_color(if state.query.is_empty() {
                    theme.dim()
                } else {
                    theme.text()
                })
                .child(if state.query.is_empty() {
                    "Filter blocks...".to_string()
                } else if state.search_focused {
                    format!("{}|", state.query)
                } else {
                    state.query.clone()
                }),
        )
        .when(!state.query.is_empty(), |d| {
            d.child(
                div()
                    .id("db-clear-search")
                    .cursor_pointer()
                    .text_size(px(11.))
                    .text_color(theme.dim())
                    .on_click(move |_, w, cx| cb_clear(DesignBlockPanelAction::ClearSearch, w, cx))
                    .child("×"),
            )
        });

    let tree = if rows_len == 0 {
        div()
            .flex_1()
            .min_h_0()
            .px_2()
            .py_2()
            .text_size(px(11.))
            .text_color(theme.dim())
            .child(if state.loading_catalog {
                "Loading design block libraries…"
            } else if state.catalog.libraries.is_empty() {
                "No design block libraries configured."
            } else {
                "No matching design blocks."
            })
            .into_any_element()
    } else {
        uniform_list("db-tree-list", rows_len, move |range, _window, _cx| {
            range
                .map(|ix| {
                    let row = &rows[ix];
                    match row {
                        PanelRow::Library {
                            name,
                            count,
                            expanded,
                            missing,
                            error,
                        } => {
                            let lib_name = name.clone();
                            let cb_l = cb_row.clone();
                            let has_err = error.is_some();
                            let arrow = if *expanded { "▾" } else { "▸" };
                            let suffix = if *missing {
                                "missing".to_string()
                            } else if has_err {
                                "error".to_string()
                            } else {
                                count.to_string()
                            };
                            let is_lib_sel = selected.is_none()
                                && selected_lib.as_deref() == Some(name.as_str());
                            div()
                                .id(("db-lib", ix))
                                .w_full()
                                .h(px(22.))
                                .px_2()
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .when(is_lib_sel, |d| d.bg(theme_row.active()))
                                .when(!is_lib_sel, |d| d.hover(|s| s.bg(theme_row.hover())))
                                .on_click(move |_, w, cx| {
                                    cb_l(DesignBlockPanelAction::ToggleLib(lib_name.clone()), w, cx)
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme_row.dim())
                                                .child(arrow),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(if *missing || has_err {
                                                    theme_row.dim()
                                                } else {
                                                    theme_row.text()
                                                })
                                                .child(name.clone()),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(if *missing || has_err {
                                            rgb(0xe05252)
                                        } else {
                                            theme_row.dim()
                                        })
                                        .child(suffix),
                                )
                                .into_any_element()
                        }
                        PanelRow::Block {
                            lib,
                            name,
                            has_sch,
                            has_pcb,
                            symlinked,
                            has_meta_error,
                        } => {
                            let is_sel = selected
                                .as_ref()
                                .is_some_and(|(sl, sb)| sl == lib && sb == name);
                            let (l_cl, n_cl) = (lib.clone(), name.clone());
                            let cb_b = cb_row.clone();
                            let badge = match (*has_sch, *has_pcb) {
                                (true, true) => "SCH+PCB",
                                (true, false) => "SCH",
                                (false, true) => "PCB",
                                (false, false) => "EMPTY",
                            };
                            div()
                                .id(("db-blk", ix))
                                .w_full()
                                .h(px(22.))
                                .pl(px(20.))
                                .pr_2()
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .when(is_sel, |d| d.bg(theme_row.active()))
                                .when(!is_sel, |d| d.hover(|s| s.bg(theme_row.hover())))
                                .on_click(move |ev, w, cx| {
                                    cb_b(
                                        DesignBlockPanelAction::Select(l_cl.clone(), n_cl.clone()),
                                        w,
                                        cx,
                                    );
                                    if ev.click_count() >= 2 {
                                        cb_b(DesignBlockPanelAction::PlaceSelected, w, cx);
                                    }
                                })
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(theme_row.text())
                                                .child(name.clone()),
                                        )
                                        .when(*symlinked, |d| {
                                            d.child(
                                                div()
                                                    .text_size(px(9.))
                                                    .text_color(theme_row.accent())
                                                    .child("LINK"),
                                            )
                                        })
                                        .when(*has_meta_error, |d| {
                                            d.child(
                                                div()
                                                    .text_size(px(10.))
                                                    .text_color(rgb(0xe0a040))
                                                    .child("!"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(9.))
                                        .text_color(theme_row.dim())
                                        .child(badge),
                                )
                                .into_any_element()
                        }
                    }
                })
                .collect()
        })
        .track_scroll(state.list_scroll.clone())
        .flex_1()
        .min_h_0()
        .into_any_element()
    };

    let preview_section = render_preview_footer(state, editor_mode, theme, cb);

    let cb_dismiss = cb.clone();
    div()
        .w(px(270.))
        .h_full()
        .flex()
        .flex_col()
        .bg(theme.panel())
        .border_r_1()
        .border_color(theme.line())
        .child(header)
        .child(search_bar)
        .when_some(state.panel_error.as_ref(), |d, err| {
            d.child(
                div()
                    .mx_2()
                    .mb_1()
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(rgb(0xe05252))
                    .bg(rgba(0xe0525222))
                    .flex()
                    .items_start()
                    .justify_between()
                    .gap_1()
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(10.))
                            .text_color(theme.text())
                            .child(err.clone()),
                    )
                    .child(
                        div()
                            .id("db-dismiss-err")
                            .cursor_pointer()
                            .text_size(px(11.))
                            .text_color(theme.dim())
                            .hover(|s| s.text_color(theme.text()))
                            .on_click(move |_, w, cx| {
                                cb_dismiss(DesignBlockPanelAction::DismissError, w, cx)
                            })
                            .child("×"),
                    ),
            )
        })
        .child(tree)
        .child(preview_section)
}

fn render_preview_footer(
    state: &DesignBlockPanelState,
    editor_mode: EditorMode,
    theme: &Theme,
    cb: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let Some(entry) = state.selected_entry() else {
        let cb_save_empty = cb.clone();
        let cb_save_sel_empty = cb.clone();
        return div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(theme.line())
            .child(
                div()
                    .h(px(140.))
                    .p_2()
                    .text_size(px(11.))
                    .text_color(theme.dim())
                    .child("Select a design block to preview."),
            )
            .when(matches!(editor_mode, EditorMode::Schematic | EditorMode::Pcb), |d| {
                let save_label = if editor_mode == EditorMode::Pcb { "Save Board…" } else { "Save Sheet…" };
                d.child(
                    div()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .id("db-btn-save-sheet")
                                .flex_1()
                                .py(px(3.))
                                .text_center()
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.line())
                                .bg(theme.bg())
                                .hover(|s| s.bg(theme.hover()))
                                .text_size(px(10.))
                                .text_color(theme.text())
                                .on_click(move |_, w, cx| {
                                    cb_save_empty(DesignBlockPanelAction::SaveSheet, w, cx)
                                })
                                .child(save_label),
                        )
                        .child(
                            div()
                                .id("db-btn-save-sel")
                                .flex_1()
                                .py(px(3.))
                                .text_center()
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.line())
                                .bg(theme.bg())
                                .hover(|s| s.bg(theme.hover()))
                                .text_size(px(10.))
                                .text_color(theme.text())
                                .on_click(move |_, w, cx| {
                                    cb_save_sel_empty(DesignBlockPanelAction::SaveSelection, w, cx)
                                })
                                .child("Save Sel…"),
                        ),
                )
            })
            .into_any_element();
    };

    let active_is_sch = state
        .active_preview_path(editor_mode)
        .map(|(is_sch, _)| is_sch);
    let cb_sch = cb.clone();
    let cb_pcb = cb.clone();

    let preview_box = {
        let frame = div()
            .h(px(148.))
            .mx_2()
            .overflow_hidden()
            .border_1()
            .border_color(theme.line())
            .bg(theme.canvas_bg())
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(11.))
            .text_color(theme.dim());
        if state.loading_preview {
            frame.child("Loading preview…").into_any_element()
        } else {
            match state.current_preview() {
                Some(Ok(preview)) => frame
                    .child(canvas::render_themed(&preview.view, &preview.scene, theme))
                    .into_any_element(),
                Some(Err(e)) => frame
                    .child(div().px_2().child(e.clone()))
                    .into_any_element(),
                None => frame
                    .child(preview_placeholder_label(active_is_sch.is_some()))
                    .into_any_element(),
            }
        }
    };

    div()
        .flex()
        .flex_col()
        .border_t_1()
        .border_color(theme.line())
        .child(
            div()
                .px_2()
                .py_1()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(theme.text())
                        .child(entry.lib_id()),
                )
                .when(entry.has_schematic() && entry.has_board(), |d| {
                    d.child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                div()
                                    .id("db-prev-sch")
                                    .px_1()
                                    .cursor_pointer()
                                    .text_size(px(10.))
                                    .border_1()
                                    .border_color(if active_is_sch == Some(true) {
                                        theme.accent()
                                    } else {
                                        theme.line()
                                    })
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_sch(
                                            DesignBlockPanelAction::SetPreviewHalf(
                                                PreviewHalf::Schematic,
                                            ),
                                            w,
                                            cx,
                                        )
                                    })
                                    .child("SCH"),
                            )
                            .child(
                                div()
                                    .id("db-prev-pcb")
                                    .px_1()
                                    .cursor_pointer()
                                    .text_size(px(10.))
                                    .border_1()
                                    .border_color(if active_is_sch == Some(false) {
                                        theme.accent()
                                    } else {
                                        theme.line()
                                    })
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_pcb(
                                            DesignBlockPanelAction::SetPreviewHalf(
                                                PreviewHalf::Board,
                                            ),
                                            w,
                                            cx,
                                        )
                                    })
                                    .child("PCB"),
                            ),
                    )
                }),
        )
        .child(preview_box)
        .child(
            div()
                .px_2()
                .py_1()
                .flex()
                .flex_col()
                .gap(px(2.))
                .when(!entry.description.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .text_color(theme.text())
                            .child(entry.description.clone()),
                    )
                })
                .when(!entry.keywords.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme.dim())
                            .child(format!("Keywords: {}", entry.keywords)),
                    )
                })
                .when(!entry.fields.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme.dim())
                            .child(
                                entry
                                    .fields
                                    .iter()
                                    .map(|(k, v)| format!("{k}: {v}"))
                                    .collect::<Vec<_>>()
                                    .join(" · "),
                            ),
                    )
                })
                .when_some(entry.metadata_error.as_ref(), |d, err| {
                    d.child(
                        div()
                            .text_size(px(10.))
                            .text_color(rgb(0xe0a040))
                            .child(err.clone()),
                    )
                }),
        )
        .child({
            let cb_place = cb.clone();
            let cb_save_sht = cb.clone();
            let cb_upd_sht = cb.clone();
            let cb_save_sel = cb.clone();
            let cb_upd_sel = cb.clone();
            let cb_props = cb.clone();
            let cb_del = cb.clone();
            let cb_rep = cb.clone();
            let cb_grp = cb.clone();
            let cb_sht = cb.clone();
            let cb_keep = cb.clone();
            let opt_row = |id: &'static str, label: &'static str, checked: bool, on_toggle: Box<dyn Fn(&mut Window, &mut gpui::App)>| {
                div()
                    .id(id)
                    .px_2()
                    .py(px(1.))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(10.))
                    .text_color(theme.text())
                    .hover(|s| s.bg(theme.hover()))
                    .on_click(move |_, w, cx| on_toggle(w, cx))
                    .child(div().text_color(if checked { theme.accent() } else { theme.dim() }).child(if checked { "[x]" } else { "[ ]" }))
                    .child(label)
            };
            div()
                .flex()
                .flex_col()
                .when(matches!(editor_mode, EditorMode::Schematic | EditorMode::Pcb), |d| {
                    d.child(
                        div()
                            .py_1()
                            .border_t_1()
                            .border_color(theme.line())
                            .flex()
                            .flex_col()
                            .child(opt_row("db-opt-rep", "Place repeated copies", state.repeated_placement, Box::new(move |w, cx| cb_rep(DesignBlockPanelAction::ToggleRepeated, w, cx))))
                            .child(opt_row("db-opt-grp", "Place as group", state.place_as_group, Box::new(move |w, cx| cb_grp(DesignBlockPanelAction::ToggleAsGroup, w, cx))))
                            .when(editor_mode == EditorMode::Schematic, |d| {
                                d.child(opt_row("db-opt-sht", "Place as sheet", state.place_as_sheet, Box::new(move |w, cx| cb_sht(DesignBlockPanelAction::ToggleAsSheet, w, cx))))
                                    .child(opt_row("db-opt-keep", "Keep annotations", state.keep_annotations, Box::new(move |w, cx| cb_keep(DesignBlockPanelAction::ToggleKeepAnnotations, w, cx))))
                            }),
                    )
                })
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .border_t_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .gap_1()
                        .when(matches!(editor_mode, EditorMode::Schematic | EditorMode::Pcb), |d| {
                            d.child(
                                div()
                                    .id("db-btn-place")
                                    .flex_1()
                                    .py(px(3.))
                                    .text_center()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.accent())
                                    .bg(theme.active())
                                    .hover(|s| s.bg(theme.hover()))
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_place(DesignBlockPanelAction::PlaceSelected, w, cx)
                                    })
                                    .child("Place"),
                            )
                        })
                        .child(
                            div()
                                .id("db-btn-props")
                                .flex_1()
                                .py(px(3.))
                                .text_center()
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.line())
                                .bg(theme.bg())
                                .hover(|s| s.bg(theme.hover()))
                                .text_size(px(11.))
                                .text_color(theme.text())
                                .on_click(move |_, w, cx| {
                                    cb_props(DesignBlockPanelAction::OpenProperties, w, cx)
                                })
                                .child("Properties…"),
                        )
                        .child(
                            div()
                                .id("db-btn-del")
                                .flex_1()
                                .py(px(3.))
                                .text_center()
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.line())
                                .bg(theme.bg())
                                .hover(|s| s.bg(theme.hover()))
                                .text_size(px(11.))
                                .text_color(rgb(0xe05252))
                                .on_click(move |_, w, cx| {
                                    cb_del(DesignBlockPanelAction::OpenDelete, w, cx)
                                })
                                .child("Delete…"),
                        ),
                )
                .when(matches!(editor_mode, EditorMode::Schematic | EditorMode::Pcb), |d| {
                    let (save_label, upd_label) = if editor_mode == EditorMode::Pcb {
                        ("Save Board…", "Update Board…")
                    } else {
                        ("Save Sheet…", "Update Sheet…")
                    };
                    d.child(
                        div()
                            .px_2()
                            .pb_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("db-btn-save-sheet")
                                    .flex_1()
                                    .py(px(3.))
                                    .text_center()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.line())
                                    .bg(theme.bg())
                                    .hover(|s| s.bg(theme.hover()))
                                    .text_size(px(10.))
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_save_sht(DesignBlockPanelAction::SaveSheet, w, cx)
                                    })
                                    .child(save_label),
                            )
                            .child(
                                div()
                                    .id("db-btn-upd-sheet")
                                    .flex_1()
                                    .py(px(3.))
                                    .text_center()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.line())
                                    .bg(theme.bg())
                                    .hover(|s| s.bg(theme.hover()))
                                    .text_size(px(10.))
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_upd_sht(DesignBlockPanelAction::UpdateFromSheet, w, cx)
                                    })
                                    .child(upd_label),
                            ),
                    )
                    .child(
                        div()
                            .px_2()
                            .pb_1()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(
                                div()
                                    .id("db-btn-save-sel")
                                    .flex_1()
                                    .py(px(3.))
                                    .text_center()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.line())
                                    .bg(theme.bg())
                                    .hover(|s| s.bg(theme.hover()))
                                    .text_size(px(10.))
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_save_sel(DesignBlockPanelAction::SaveSelection, w, cx)
                                    })
                                    .child("Save Sel…"),
                            )
                            .child(
                                div()
                                    .id("db-btn-upd-sel")
                                    .flex_1()
                                    .py(px(3.))
                                    .text_center()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.line())
                                    .bg(theme.bg())
                                    .hover(|s| s.bg(theme.hover()))
                                    .text_size(px(10.))
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_upd_sel(DesignBlockPanelAction::UpdateFromSelection, w, cx)
                                    })
                                    .child("Update Sel…"),
                            ),
                    )
                })
        })
        .into_any_element()
}

fn prop_input_box(
    id: impl Into<gpui::ElementId>,
    value: &str,
    placeholder: &str,
    focused: bool,
    theme: &Theme,
    focus_target: BlockPropFocus,
    cb: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let cb_c = cb.clone();
    let display = if value.is_empty() && !focused {
        placeholder.to_string()
    } else if focused {
        format!("{value}|")
    } else {
        value.to_string()
    };
    let text_col = if value.is_empty() && !focused {
        theme.dim()
    } else {
        theme.text()
    };
    div()
        .id(id)
        .w_full()
        .px_2()
        .py(px(4.))
        .bg(theme.bg())
        .border_1()
        .border_color(if focused { theme.accent() } else { theme.line() })
        .cursor_text()
        .text_size(px(12.))
        .text_color(text_col)
        .on_click(move |_, w, cx| cb_c(DesignBlockPanelAction::PropsFocus(focus_target), w, cx))
        .child(display)
}

pub fn render_properties_dialog(
    dlg: &BlockPropertiesDialog,
    theme: &Theme,
    cb: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let cb_cancel = cb.clone();
    let cb_close = cb.clone();
    let cb_save = cb.clone();
    let cb_add = cb.clone();
    let cb_reload = cb.clone();
    let cb_dmg = cb.clone();
    let cb_ow = cb.clone();

    let mut fields_list = div().flex().flex_col().gap_1();
    for (idx, (k, v)) in dlg.fields.iter().enumerate() {
        let cb_rm = cb.clone();
        fields_list = fields_list.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(px(140.)).child(prop_input_box(
                    ("db-prop-fk", idx),
                    k,
                    "Field name",
                    dlg.focus == BlockPropFocus::FieldKey(idx),
                    theme,
                    BlockPropFocus::FieldKey(idx),
                    cb,
                )))
                .child(div().flex_1().child(prop_input_box(
                    ("db-prop-fv", idx),
                    v,
                    "Value",
                    dlg.focus == BlockPropFocus::FieldValue(idx),
                    theme,
                    BlockPropFocus::FieldValue(idx),
                    cb,
                )))
                .child(
                    div()
                        .id(("db-prop-rm", idx))
                        .px_2()
                        .py(px(4.))
                        .cursor_pointer()
                        .border_1()
                        .border_color(theme.line())
                        .text_size(px(11.))
                        .text_color(theme.dim())
                        .hover(|s| s.text_color(rgb(0xe05252)))
                        .on_click(move |_, w, cx| {
                            cb_rm(DesignBlockPanelAction::PropsRemoveField(idx), w, cx)
                        })
                        .child("×"),
                ),
        );
    }

    div()
        .id("db-props-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000088))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .child(
            div()
                .w(px(480.))
                .bg(theme.panel())
                .border_1()
                .border_color(theme.line())
                .flex()
                .flex_col()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.text())
                                .child(format!(
                                    "Design Block Properties — {}",
                                    dlg.entry.lib_id()
                                )),
                        )
                        .child(
                            div()
                                .id("db-props-x")
                                .cursor_pointer()
                                .px_1()
                                .text_size(px(12.))
                                .text_color(theme.dim())
                                .hover(|s| s.text_color(theme.text()))
                                .on_click(move |_, w, cx| {
                                    cb_close(DesignBlockPanelAction::PropsCancel, w, cx)
                                })
                                .child("×"),
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.dim())
                                        .child("NAME"),
                                )
                                .child(prop_input_box(
                                    "db-prop-name",
                                    &dlg.name,
                                    "Block name",
                                    dlg.focus == BlockPropFocus::Name,
                                    theme,
                                    BlockPropFocus::Name,
                                    cb,
                                )),
                        )
                        .when(dlg.is_renaming(), |d| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xe0a040))
                                    .bg(rgba(0xe0a04018))
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .child("Links in open documents do not follow a rename."),
                            )
                        })
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.dim())
                                        .child("KEYWORDS"),
                                )
                                .child(prop_input_box(
                                    "db-prop-kw",
                                    &dlg.keywords,
                                    "Space-separated keywords",
                                    dlg.focus == BlockPropFocus::Keywords,
                                    theme,
                                    BlockPropFocus::Keywords,
                                    cb,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.dim())
                                        .child("DESCRIPTION"),
                                )
                                .child(prop_input_box(
                                    "db-prop-desc",
                                    &dlg.description,
                                    "Block description",
                                    dlg.focus == BlockPropFocus::Description,
                                    theme,
                                    BlockPropFocus::Description,
                                    cb,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme.dim())
                                                .child("FIELDS"),
                                        )
                                        .child(
                                            div()
                                                .id("db-prop-add-field")
                                                .px_2()
                                                .py(px(2.))
                                                .cursor_pointer()
                                                .border_1()
                                                .border_color(theme.line())
                                                .text_size(px(10.))
                                                .text_color(theme.text())
                                                .hover(|s| s.bg(theme.hover()))
                                                .on_click(move |_, w, cx| {
                                                    cb_add(
                                                        DesignBlockPanelAction::PropsAddField,
                                                        w,
                                                        cx,
                                                    )
                                                })
                                                .child("+ Add field"),
                                        ),
                                )
                                .child(fields_list),
                        )
                        .when(dlg.entry.metadata_error.is_some(), |d| {
                            d.child(
                                div()
                                    .id("db-prop-replace-dmg")
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xe0a040))
                                    .bg(rgba(0xe0a04018))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_dmg(
                                            DesignBlockPanelAction::PropsToggleReplaceDamaged,
                                            w,
                                            cx,
                                        )
                                    })
                                    .child(if dlg.replace_damaged { "[x]" } else { "[ ]" })
                                    .child(
                                        "Back up unreadable metadata to .json.bak and replace it",
                                    ),
                            )
                        })
                        .when(dlg.needs_overwrite_confirm, |d| {
                            d.child(
                                div()
                                    .id("db-prop-allow-ow")
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xe0a040))
                                    .bg(rgba(0xe0a04018))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_ow(
                                            DesignBlockPanelAction::PropsToggleAllowOverwrite,
                                            w,
                                            cx,
                                        )
                                    })
                                    .child(if dlg.allow_overwrite { "[x]" } else { "[ ]" })
                                    .child(format!(
                                        "Overwrite existing design block '{}'",
                                        dlg.name
                                    )),
                            )
                        })
                        .when_some(dlg.error.as_ref(), |d, err| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xe05252))
                                    .bg(rgba(0xe0525222))
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .child(err.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .when(dlg.external_conflict, |d| {
                            d.child(
                                div()
                                    .id("db-props-reload")
                                    .px_3()
                                    .py_1()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.accent())
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .hover(|s| s.bg(theme.hover()))
                                    .on_click(move |_, w, cx| {
                                        cb_reload(DesignBlockPanelAction::PropsReload, w, cx)
                                    })
                                    .child("Reload"),
                            )
                        })
                        .child(
                            div()
                                .id("db-props-cancel")
                                .px_3()
                                .py_1()
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.line())
                                .text_size(px(11.))
                                .text_color(theme.text())
                                .hover(|s| s.bg(theme.hover()))
                                .on_click(move |_, w, cx| {
                                    cb_cancel(DesignBlockPanelAction::PropsCancel, w, cx)
                                })
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("db-props-save")
                                .px_3()
                                .py_1()
                                .when(!dlg.busy, |d| d.cursor_pointer().hover(|s| s.bg(theme.hover())))
                                .border_1()
                                .border_color(if dlg.busy { theme.line() } else { theme.accent() })
                                .bg(theme.active())
                                .text_size(px(11.))
                                .text_color(if dlg.busy { theme.dim() } else { theme.text() })
                                .when(!dlg.busy, |d| {
                                    d.on_click(move |_, w, cx| {
                                        cb_save(DesignBlockPanelAction::PropsSave, w, cx)
                                    })
                                })
                                .child(if dlg.busy { "Saving…" } else { "Save" }),
                        ),
                ),
        )
}

pub fn render_delete_dialog(
    dlg: &BlockDeleteDialog,
    theme: &Theme,
    cb: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let cb_cancel = cb.clone();
    let cb_close = cb.clone();
    let cb_confirm = cb.clone();
    div()
        .id("db-del-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000088))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .child(
            div()
                .w(px(420.))
                .bg(theme.panel())
                .border_1()
                .border_color(theme.line())
                .flex()
                .flex_col()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.text())
                                .child("Delete Design Block"),
                        )
                        .child(
                            div()
                                .id("db-del-x")
                                .cursor_pointer()
                                .px_1()
                                .text_size(px(12.))
                                .text_color(theme.dim())
                                .hover(|s| s.text_color(theme.text()))
                                .on_click(move |_, w, cx| {
                                    cb_close(DesignBlockPanelAction::DeleteCancel, w, cx)
                                })
                                .child("×"),
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.text())
                                .child(format!(
                                    "Delete design block '{}' from library '{}'?",
                                    dlg.entry.name, dlg.entry.lib_name
                                )),
                        )
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.dim())
                                .child(
                                    "This removes the .kicad_block folder from disk. Open documents are not modified.",
                                ),
                        )
                        .when_some(dlg.error.as_ref(), |d, err| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xe05252))
                                    .bg(rgba(0xe0525222))
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .child(err.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .child(
                            div()
                                .id("db-del-cancel")
                                .px_3()
                                .py_1()
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.line())
                                .text_size(px(11.))
                                .text_color(theme.text())
                                .hover(|s| s.bg(theme.hover()))
                                .on_click(move |_, w, cx| {
                                    cb_cancel(DesignBlockPanelAction::DeleteCancel, w, cx)
                                })
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("db-del-confirm")
                                .px_3()
                                .py_1()
                                .when(!dlg.busy, |d| {
                                    d.cursor_pointer().hover(|s| s.bg(rgba(0xe0525255)))
                                })
                                .border_1()
                                .border_color(if dlg.busy { theme.line() } else { rgb(0xe05252) })
                                .bg(rgba(0xe0525233))
                                .text_size(px(11.))
                                .text_color(if dlg.busy { theme.dim() } else { theme.text() })
                                .when(!dlg.busy, |d| {
                                    d.on_click(move |_, w, cx| {
                                        cb_confirm(DesignBlockPanelAction::DeleteConfirm, w, cx)
                                    })
                                })
                                .child(if dlg.busy { "Deleting…" } else { "Delete" }),
                        ),
                ),
        )
}

/// Render the Step 2b Sheet Properties dialog (and its 3-choice existing-file Link prompt).
pub fn render_block_sheet_dialog(
    dlg: &BlockSheetDialog,
    theme: &Theme,
    on_action: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let cb_close = on_action.clone();
    let cb_name = on_action.clone();
    let cb_file = on_action.clone();
    let cb_cancel = on_action.clone();
    let cb_ok = on_action.clone();
    let cb_link = on_action.clone();
    let cb_new = on_action.clone();
    let cb_back = on_action.clone();

    let has_prompt = dlg.existing_prompt.is_some() || dlg.missing_subsheets_prompt.is_some();
    let name_focused = !has_prompt && dlg.focus == BlockSheetFocus::Name;
    let file_focused = !has_prompt && dlg.focus == BlockSheetFocus::File;

    div()
        .id("design-block-sheet-modal")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000088))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .child(
            div()
                .w(px(460.))
                .bg(theme.panel())
                .border_1()
                .border_color(theme.line())
                .flex()
                .flex_col()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(theme.text())
                                .child(format!("Sheet Properties — {}", dlg.entry.name)),
                        )
                        .child(
                            div()
                                .id("db-sheet-x")
                                .cursor_pointer()
                                .px_1()
                                .text_size(px(12.))
                                .text_color(theme.dim())
                                .hover(|s| s.text_color(theme.text()))
                                .on_click(move |_, w, cx| {
                                    cb_close(DesignBlockPanelAction::SheetCancel, w, cx)
                                })
                                .child("×"),
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.dim())
                                        .child("SHEET NAME"),
                                )
                                .child(
                                    div()
                                        .id("db-sheet-name")
                                        .px_2()
                                        .py_1()
                                        .border_1()
                                        .border_color(if name_focused {
                                            theme.accent()
                                        } else {
                                            theme.line()
                                        })
                                        .bg(theme.bg())
                                        .text_size(px(12.))
                                        .text_color(theme.text())
                                        .cursor_text()
                                        .on_click(move |_, w, cx| {
                                            cb_name(
                                                DesignBlockPanelAction::SheetFocus(
                                                    BlockSheetFocus::Name,
                                                ),
                                                w,
                                                cx,
                                            )
                                        })
                                        .child(if dlg.sheet_name.is_empty() {
                                            " ".to_string()
                                        } else {
                                            dlg.sheet_name.clone()
                                        }),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.dim())
                                        .child("SHEET FILE"),
                                )
                                .child(
                                    div()
                                        .id("db-sheet-file")
                                        .px_2()
                                        .py_1()
                                        .border_1()
                                        .border_color(if file_focused {
                                            theme.accent()
                                        } else {
                                            theme.line()
                                        })
                                        .bg(theme.bg())
                                        .text_size(px(12.))
                                        .text_color(theme.text())
                                        .cursor_text()
                                        .on_click(move |_, w, cx| {
                                            cb_file(
                                                DesignBlockPanelAction::SheetFocus(
                                                    BlockSheetFocus::File,
                                                ),
                                                w,
                                                cx,
                                            )
                                        })
                                        .child(if dlg.sheet_file.is_empty() {
                                            " ".to_string()
                                        } else {
                                            dlg.sheet_file.clone()
                                        }),
                                ),
                        )
                        .when_some(dlg.existing_prompt.as_ref(), |d, prompt| {
                            let cb_link = cb_link.clone();
                            let cb_new = cb_new.clone();
                            let cb_back = cb_back.clone();
                            d.child(
                                div()
                                    .p_2()
                                    .border_1()
                                    .border_color(rgb(0xe0a040))
                                    .bg(rgba(0xe0a04018))
                                    .flex()
                                    .flex_col()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(theme.text())
                                            .child(format!(
                                                "'{}' already exists. Link '{}' to this file?",
                                                prompt.display_file, dlg.sheet_name
                                            )),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(theme.dim())
                                            .child(format!(
                                                "Linking shares the existing file without overwriting it. Or copy the block to '{}'.",
                                                prompt.suggested_new_file
                                            )),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .id("db-sheet-link-existing")
                                                    .px_2()
                                                    .py_1()
                                                    .cursor_pointer()
                                                    .border_1()
                                                    .border_color(theme.accent())
                                                    .bg(theme.hover())
                                                    .text_size(px(11.))
                                                    .text_color(theme.text())
                                                    .hover(|s| s.bg(theme.panel()))
                                                    .on_click(move |_, w, cx| {
                                                        cb_link(
                                                            DesignBlockPanelAction::SheetLinkExisting,
                                                            w,
                                                            cx,
                                                        )
                                                    })
                                                    .child("Link to existing file"),
                                            )
                                            .child(
                                                div()
                                                    .id("db-sheet-use-new")
                                                    .px_2()
                                                    .py_1()
                                                    .cursor_pointer()
                                                    .border_1()
                                                    .border_color(theme.line())
                                                    .text_size(px(11.))
                                                    .text_color(theme.text())
                                                    .hover(|s| s.bg(theme.hover()))
                                                    .on_click(move |_, w, cx| {
                                                        cb_new(
                                                            DesignBlockPanelAction::SheetUseNewFile,
                                                            w,
                                                            cx,
                                                        )
                                                    })
                                                    .child(format!(
                                                        "Use '{}'",
                                                        prompt.suggested_new_file
                                                    )),
                                            )
                                            .child(
                                                div()
                                                    .id("db-sheet-existing-back")
                                                    .px_2()
                                                    .py_1()
                                                    .cursor_pointer()
                                                    .border_1()
                                                    .border_color(theme.line())
                                                    .text_size(px(11.))
                                                    .text_color(theme.dim())
                                                    .hover(|s| s.bg(theme.hover()))
                                                    .on_click(move |_, w, cx| {
                                                        cb_back(
                                                            DesignBlockPanelAction::SheetExistingBack,
                                                            w,
                                                            cx,
                                                        )
                                                    })
                                                    .child("Back"),
                                            ),
                                    ),
                            )
                        })
                        .when_some(dlg.missing_subsheets_prompt.as_ref(), |d, prompt| {
                            d.child(render_missing_subsheets_box(
                                &prompt.missing_files,
                                DesignBlockPanelAction::SheetMissingCancel,
                                DesignBlockPanelAction::SheetMissingProceed,
                                theme,
                                on_action,
                            ))
                        })
                        .when_some(dlg.error.as_ref(), |d, err| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xe05252))
                                    .bg(rgba(0xe0525222))
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .child(err.clone()),
                            )
                        }),
                )
                .when(!has_prompt, |d| {
                    d.child(
                        div()
                            .px_3()
                            .py_2()
                            .border_t_1()
                            .border_color(theme.line())
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("db-sheet-cancel")
                                    .px_3()
                                    .py_1()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.line())
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .hover(|s| s.bg(theme.hover()))
                                    .on_click(move |_, w, cx| {
                                        cb_cancel(DesignBlockPanelAction::SheetCancel, w, cx)
                                    })
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id("db-sheet-ok")
                                    .px_3()
                                    .py_1()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.accent())
                                    .bg(theme.hover())
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .hover(|s| s.bg(theme.panel()))
                                    .on_click(move |_, w, cx| {
                                        cb_ok(DesignBlockPanelAction::SheetConfirm, w, cx)
                                    })
                                    .child("OK"),
                            ),
                    )
                }),
        )
}

fn render_missing_subsheets_box(
    missing_files: &[String],
    cancel_action: DesignBlockPanelAction,
    proceed_action: DesignBlockPanelAction,
    theme: &Theme,
    on_action: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let cb_cancel = on_action.clone();
    let cb_proceed = on_action.clone();
    let list = missing_files.join(", ");
    div()
        .p_2()
        .border_1()
        .border_color(rgb(0xe0a040))
        .bg(rgba(0xe0a04018))
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme.text())
                .child("The entire schematic could not be loaded. Missing or unreadable sub-sheets:"),
        )
        .child(
            div()
                .text_size(px(10.))
                .text_color(theme.dim())
                .child(list),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .id("db-sheet-missing-cancel")
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .border_1()
                        .border_color(theme.accent())
                        .bg(theme.hover())
                        .text_size(px(11.))
                        .text_color(theme.text())
                        .hover(|s| s.bg(theme.panel()))
                        .on_click(move |_, w, cx| cb_cancel(cancel_action.clone(), w, cx))
                        .child("Cancel"),
                )
                .child(
                    div()
                        .id("db-sheet-missing-proceed")
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .border_1()
                        .border_color(theme.line())
                        .text_size(px(11.))
                        .text_color(theme.text())
                        .hover(|s| s.bg(theme.hover()))
                        .on_click(move |_, w, cx| cb_proceed(proceed_action.clone(), w, cx))
                        .child("Use partial schematic"),
                ),
        )
}

/// Centered modal reusing `render_missing_subsheets_box` for content-mode design-block placement
/// (linked or unlinked) when any referenced sub-sheet is missing or unreadable.
pub fn render_content_missing_subsheets_dialog(
    dlg: &PendingContentMissingDialog,
    theme: &Theme,
    on_action: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let cb_close = on_action.clone();
    div()
        .id("design-block-content-missing-modal")
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .bg(rgba(0x00000088))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w(px(460.))
                .bg(theme.panel())
                .border_1()
                .border_color(theme.line())
                .flex()
                .flex_col()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.))
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text())
                                .child(format!("Place Design Block: {}", dlg.name)),
                        )
                        .child(
                            div()
                                .id("db-content-missing-close")
                                .px_1()
                                .cursor_pointer()
                                .text_size(px(11.))
                                .text_color(theme.dim())
                                .hover(|s| s.text_color(theme.text()))
                                .on_click(move |_, w, cx| {
                                    cb_close(DesignBlockPanelAction::ContentMissingCancel, w, cx)
                                })
                                .child("×"),
                        ),
                )
                .child(div().p_3().child(render_missing_subsheets_box(
                    &dlg.missing_files,
                    DesignBlockPanelAction::ContentMissingCancel,
                    DesignBlockPanelAction::ContentMissingProceed,
                    theme,
                    on_action,
                ))),
        )
}

fn save_sheet_input_box(
    id: impl Into<gpui::ElementId>,
    value: &str,
    placeholder: &str,
    focused: bool,
    readonly: bool,
    theme: &Theme,
    focus_target: BlockPropFocus,
    cb: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let cb_c = cb.clone();
    let display = if value.is_empty() && !focused {
        placeholder.to_string()
    } else if focused && !readonly {
        format!("{value}|")
    } else {
        value.to_string()
    };
    let text_col = if readonly || (value.is_empty() && !focused) {
        theme.dim()
    } else {
        theme.text()
    };
    div()
        .id(id)
        .w_full()
        .px_2()
        .py(px(4.))
        .bg(theme.bg())
        .border_1()
        .border_color(if focused && !readonly {
            theme.accent()
        } else {
            theme.line()
        })
        .when(!readonly, |d| {
            d.cursor_text().on_click(move |_, w, cx| {
                cb_c(DesignBlockPanelAction::SaveSheetFocus(focus_target), w, cx)
            })
        })
        .text_size(px(12.))
        .text_color(text_col)
        .child(display)
}

pub(crate) fn preview_placeholder_label(has_preview_file: bool) -> &'static str {
    if has_preview_file {
        "Preview not loaded"
    } else {
        "Empty block (no schematic or board file)"
    }
}

pub(crate) fn save_overwrite_preserve_note(is_board: bool, is_update: bool) -> &'static str {
    match (is_board, is_update) {
        (true, true) => {
            "Existing schematic files, metadata, and other files in the block folder are preserved."
        }
        (true, false) => {
            "Description, keywords, and fields are replaced by this dialog. Existing schematic files, unknown JSON keys, and other files in the block folder are preserved."
        }
        (false, true) => "Existing board files and other files in the block folder are preserved.",
        (false, false) => {
            "Description, keywords, and fields are replaced by this dialog. Existing board files, unknown JSON keys, and other files in the block folder are preserved."
        }
    }
}

/// Render the Step 3a Save Sheet as Design Block / Update Design Block from Sheet dialog
/// (and its overwrite confirmation step).
pub fn render_save_sheet_dialog(
    dlg: &BlockSaveSheetDialog,
    theme: &Theme,
    cb: &DesignBlockPanelCallback,
) -> impl IntoElement {
    let cb_close = cb.clone();
    let cb_cancel = cb.clone();
    let cb_confirm_ow = cb.clone();
    let cb_submit = cb.clone();
    let cb_add = cb.clone();
    let cb_dmg = cb.clone();
    let cb_reload = cb.clone();

    let is_board = dlg.source.is_board();
    if let Some(missing) = &dlg.missing_subsheets {
        let title = if dlg.is_update {
            format!("Update Design Block: {}", dlg.name)
        } else {
            format!("Save Design Block: {}", dlg.name)
        };
        return div()
            .id("db-save-sheet-missing-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000088))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .child(
                div()
                    .w(px(460.))
                    .bg(theme.panel())
                    .border_1()
                    .border_color(theme.line())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(theme.line())
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(12.)).text_color(theme.text()).child(title))
                            .child(
                                div()
                                    .id("db-save-missing-x")
                                    .cursor_pointer()
                                    .px_1()
                                    .text_size(px(12.))
                                    .text_color(theme.dim())
                                    .hover(|s| s.text_color(theme.text()))
                                    .on_click(move |_, w, cx| {
                                        cb_close(
                                            DesignBlockPanelAction::SaveSheetCancelMissing,
                                            w,
                                            cx,
                                        )
                                    })
                                    .child("×"),
                            ),
                    )
                    .child(div().p_3().child(render_missing_subsheets_box(
                        missing,
                        DesignBlockPanelAction::SaveSheetCancelMissing,
                        DesignBlockPanelAction::SaveSheetProceedMissing,
                        theme,
                        cb,
                    ))),
            )
            .into_any_element();
    }
    if let Some(prompt) = &dlg.overwrite_prompt {
        let title = if dlg.is_update {
            if is_board {
                "Overwrite Existing Layout"
            } else {
                "Overwrite Existing Schematic"
            }
        } else {
            "Overwrite Existing Design Block"
        };
        let preserve_note = save_overwrite_preserve_note(is_board, dlg.is_update);
        return div()
            .id("db-save-sheet-ow-backdrop")
            .absolute()
            .inset_0()
            .bg(rgba(0x00000088))
            .flex()
            .items_center()
            .justify_center()
            .occlude()
            .child(
                div()
                    .w(px(440.))
                    .bg(theme.panel())
                    .border_1()
                    .border_color(theme.line())
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .border_b_1()
                            .border_color(theme.line())
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(12.)).text_color(theme.text()).child(title))
                            .child(
                                div()
                                    .id("db-save-ow-x")
                                    .cursor_pointer()
                                    .px_1()
                                    .text_size(px(12.))
                                    .text_color(theme.dim())
                                    .hover(|s| s.text_color(theme.text()))
                                    .on_click(move |_, w, cx| {
                                        cb_close(DesignBlockPanelAction::SaveSheetCancel, w, cx)
                                    })
                                    .child("×"),
                            ),
                    )
                    .child(
                        div()
                            .p_3()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(theme.text())
                                    .child(prompt.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(theme.dim())
                                    .child(preserve_note),
                            )
                            .when(!dlg.warnings.is_empty(), |d| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_1()
                                        .border_1()
                                        .border_color(rgb(0xd4a024))
                                        .bg(rgba(0xd4a02422))
                                        .text_size(px(11.))
                                        .text_color(theme.text())
                                        .child(dlg.warnings.join(" ")),
                                )
                            })
                            .when_some(dlg.error.as_ref(), |d, err| {
                                d.child(
                                    div()
                                        .px_2()
                                        .py_1()
                                        .border_1()
                                        .border_color(rgb(0xe05252))
                                        .bg(rgba(0xe0525222))
                                        .text_size(px(11.))
                                        .text_color(theme.text())
                                        .child(err.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .px_3()
                            .py_2()
                            .border_t_1()
                            .border_color(theme.line())
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .id("db-save-ow-cancel")
                                    .px_3()
                                    .py_1()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.line())
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .hover(|s| s.bg(theme.hover()))
                                    .on_click(move |_, w, cx| {
                                        cb_cancel(DesignBlockPanelAction::SaveSheetCancel, w, cx)
                                    })
                                    .child("Cancel"),
                            )
                            .child(
                                div()
                                    .id("db-save-ow-ok")
                                    .px_3()
                                    .py_1()
                                    .when(!dlg.busy, |d| {
                                        d.cursor_pointer().hover(|s| s.bg(theme.hover()))
                                    })
                                    .border_1()
                                    .border_color(if dlg.busy {
                                        theme.line()
                                    } else {
                                        theme.accent()
                                    })
                                    .bg(theme.active())
                                    .text_size(px(11.))
                                    .text_color(if dlg.busy { theme.dim() } else { theme.text() })
                                    .when(!dlg.busy, |d| {
                                        d.on_click(move |_, w, cx| {
                                            cb_confirm_ow(
                                                DesignBlockPanelAction::SaveSheetConfirmOverwrite,
                                                w,
                                                cx,
                                            )
                                        })
                                    })
                                    .child(if dlg.busy { "Saving…" } else { "Overwrite" }),
                            ),
                    ),
            )
            .into_any_element();
    }

    let mut fields_list = div().flex().flex_col().gap_1();
    for (idx, (k, v)) in dlg.fields.iter().enumerate() {
        let cb_rm = cb.clone();
        fields_list = fields_list.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(div().w(px(140.)).child(save_sheet_input_box(
                    ("db-save-fk", idx),
                    k,
                    "Field name",
                    dlg.focus == BlockPropFocus::FieldKey(idx),
                    false,
                    theme,
                    BlockPropFocus::FieldKey(idx),
                    cb,
                )))
                .child(div().flex_1().child(save_sheet_input_box(
                    ("db-save-fv", idx),
                    v,
                    "Value",
                    dlg.focus == BlockPropFocus::FieldValue(idx),
                    false,
                    theme,
                    BlockPropFocus::FieldValue(idx),
                    cb,
                )))
                .child(
                    div()
                        .id(("db-save-rm", idx))
                        .px_2()
                        .py(px(4.))
                        .cursor_pointer()
                        .border_1()
                        .border_color(theme.line())
                        .text_size(px(11.))
                        .text_color(theme.dim())
                        .hover(|s| s.text_color(rgb(0xe05252)))
                        .on_click(move |_, w, cx| {
                            cb_rm(DesignBlockPanelAction::SaveSheetRemoveField(idx), w, cx)
                        })
                        .child("×"),
                ),
        );
    }

    let is_sel = matches!(
        dlg.source,
        SaveBlockSource::Selection { .. } | SaveBlockSource::BoardSelection { .. }
    );
    let heading = match (dlg.is_update, is_sel, is_board) {
        (true, true, _) => format!(
            "Update Design Block from Selection — {}:{}",
            dlg.lib_name, dlg.name
        ),
        (true, false, true) => format!(
            "Update Design Block from Board — {}:{}",
            dlg.lib_name, dlg.name
        ),
        (true, false, false) => format!(
            "Update Design Block from Sheet — {}:{}",
            dlg.lib_name, dlg.name
        ),
        (false, true, _) => format!("Save Selection as Design Block — {}", dlg.lib_name),
        (false, false, true) => format!("Save Board as Design Block — {}", dlg.lib_name),
        (false, false, false) => format!("Save Sheet as Design Block — {}", dlg.lib_name),
    };
    let submit_label = if dlg.busy {
        "Saving…"
    } else if dlg.is_update {
        "Update"
    } else {
        "Save"
    };

    div()
        .id("db-save-sheet-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000088))
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .child(
            div()
                .w(px(480.))
                .bg(theme.panel())
                .border_1()
                .border_color(theme.line())
                .flex()
                .flex_col()
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(12.)).text_color(theme.text()).child(heading))
                        .child(
                            div()
                                .id("db-save-sheet-x")
                                .cursor_pointer()
                                .px_1()
                                .text_size(px(12.))
                                .text_color(theme.dim())
                                .hover(|s| s.text_color(theme.text()))
                                .on_click(move |_, w, cx| {
                                    cb_close(DesignBlockPanelAction::SaveSheetCancel, w, cx)
                                })
                                .child("×"),
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(div().text_size(px(10.)).text_color(theme.dim()).child("NAME"))
                                .child(save_sheet_input_box(
                                    "db-save-name",
                                    &dlg.name,
                                    "Block name",
                                    dlg.focus == BlockPropFocus::Name,
                                    dlg.is_update,
                                    theme,
                                    BlockPropFocus::Name,
                                    cb,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.dim())
                                        .child("KEYWORDS"),
                                )
                                .child(save_sheet_input_box(
                                    "db-save-kw",
                                    &dlg.keywords,
                                    "Space-separated keywords",
                                    dlg.focus == BlockPropFocus::Keywords,
                                    false,
                                    theme,
                                    BlockPropFocus::Keywords,
                                    cb,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(10.))
                                        .text_color(theme.dim())
                                        .child("DESCRIPTION"),
                                )
                                .child(save_sheet_input_box(
                                    "db-save-desc",
                                    &dlg.description,
                                    "Block description",
                                    dlg.focus == BlockPropFocus::Description,
                                    false,
                                    theme,
                                    BlockPropFocus::Description,
                                    cb,
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(10.))
                                                .text_color(theme.dim())
                                                .child("FIELDS"),
                                        )
                                        .child(
                                            div()
                                                .id("db-save-add-field")
                                                .px_2()
                                                .py(px(2.))
                                                .cursor_pointer()
                                                .border_1()
                                                .border_color(theme.line())
                                                .text_size(px(10.))
                                                .text_color(theme.text())
                                                .hover(|s| s.bg(theme.hover()))
                                                .on_click(move |_, w, cx| {
                                                    cb_add(
                                                        DesignBlockPanelAction::SaveSheetAddField,
                                                        w,
                                                        cx,
                                                    )
                                                })
                                                .child("+ Add field"),
                                        ),
                                )
                                .child(fields_list),
                        )
                        .when(dlg.damaged_meta, |d| {
                            d.child(
                                div()
                                    .id("db-save-replace-dmg")
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xe0a040))
                                    .bg(rgba(0xe0a04018))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .on_click(move |_, w, cx| {
                                        cb_dmg(
                                            DesignBlockPanelAction::SaveSheetToggleReplaceDamaged,
                                            w,
                                            cx,
                                        )
                                    })
                                    .child(if dlg.replace_damaged { "[x]" } else { "[ ]" })
                                    .child(
                                        "Back up unreadable metadata to .json.bak and replace it",
                                    ),
                            )
                        })
                        .when(!dlg.warnings.is_empty(), |d| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xd4a024))
                                    .bg(rgba(0xd4a02422))
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .child(dlg.warnings.join(" ")),
                            )
                        })
                        .when_some(dlg.error.as_ref(), |d, err| {
                            d.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .border_1()
                                    .border_color(rgb(0xe05252))
                                    .bg(rgba(0xe0525222))
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .child(err.clone()),
                            )
                        }),
                )
                .child(
                    div()
                        .px_3()
                        .py_2()
                        .border_t_1()
                        .border_color(theme.line())
                        .flex()
                        .items_center()
                        .justify_end()
                        .gap_2()
                        .when(dlg.external_conflict, |d| {
                            d.child(
                                div()
                                    .id("db-save-reload")
                                    .px_3()
                                    .py_1()
                                    .cursor_pointer()
                                    .border_1()
                                    .border_color(theme.accent())
                                    .text_size(px(11.))
                                    .text_color(theme.text())
                                    .hover(|s| s.bg(theme.hover()))
                                    .on_click(move |_, w, cx| {
                                        cb_reload(DesignBlockPanelAction::SaveSheetReload, w, cx)
                                    })
                                    .child("Reload"),
                            )
                        })
                        .child(
                            div()
                                .id("db-save-cancel")
                                .px_3()
                                .py_1()
                                .cursor_pointer()
                                .border_1()
                                .border_color(theme.line())
                                .text_size(px(11.))
                                .text_color(theme.text())
                                .hover(|s| s.bg(theme.hover()))
                                .on_click(move |_, w, cx| {
                                    cb_cancel(DesignBlockPanelAction::SaveSheetCancel, w, cx)
                                })
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("db-save-ok")
                                .px_3()
                                .py_1()
                                .when(!dlg.busy, |d| {
                                    d.cursor_pointer().hover(|s| s.bg(theme.hover()))
                                })
                                .border_1()
                                .border_color(if dlg.busy {
                                    theme.line()
                                } else {
                                    theme.accent()
                                })
                                .bg(theme.active())
                                .text_size(px(11.))
                                .text_color(if dlg.busy { theme.dim() } else { theme.text() })
                                .when(!dlg.busy, |d| {
                                    d.on_click(move |_, w, cx| {
                                        cb_submit(DesignBlockPanelAction::SaveSheetSubmit, w, cx)
                                    })
                                })
                                .child(submit_label),
                        ),
                ),
        )
        .into_any_element()
}

/// Progress dialog shown while Apply Design Block Layout processes multiple groups in the background.
pub fn render_apply_progress_dialog(
    dlg: &ApplyProgressDialog,
    theme: &Theme,
    cb: &DesignBlockPanelCallback,
) -> gpui::AnyElement {
    let cb_cancel = cb.clone();
    let cur = dlg.current();
    div()
        .id("db-apply-progress-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000088))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w(px(380.))
                .bg(theme.panel())
                .border_1()
                .border_color(theme.line())
                .p_4()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text())
                        .child("Applying Design Block Layouts"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme.text())
                        .child(format!(
                            "Applying layout to group {cur} of {}...",
                            dlg.total
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .id("db-apply-progress-cancel")
                                .px_3()
                                .py_1()
                                .bg(theme.bg())
                                .border_1()
                                .border_color(theme.line())
                                .cursor_pointer()
                                .text_size(px(11.))
                                .text_color(theme.text())
                                .on_click(move |_, w, cx| {
                                    cb_cancel(DesignBlockPanelAction::CancelApplyLayout, w, cx)
                                })
                                .child("Cancel"),
                        ),
                ),
        )
        .into_any_element()
}

/// Summary dialog shown after Apply Design Block Layout when >1 group was targeted,
/// any unlinked group was skipped, or any group failed (matching KiCad 17.4 `pcb_control.cpp:1847`).
pub fn render_apply_summary_dialog(
    dlg: &ApplySummaryDialog,
    theme: &Theme,
    cb: &DesignBlockPanelCallback,
) -> gpui::AnyElement {
    let cb_ok = cb.clone();
    div()
        .id("db-apply-summary-backdrop")
        .absolute()
        .inset_0()
        .bg(rgba(0x00000088))
        .flex()
        .items_center()
        .justify_center()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w(px(440.))
                .max_h(px(460.))
                .bg(theme.panel())
                .border_1()
                .border_color(theme.line())
                .p_4()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(13.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(theme.text())
                        .child("Apply Design Block Layout"),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(12.))
                        .text_color(theme.text())
                        .child(format!(
                            "Applied design block layout to {} of {} group(s).",
                            dlg.applied, dlg.total
                        )),
                )
                .when(dlg.skipped_no_link > 0, |d| {
                    d.child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.))
                            .text_color(theme.dim())
                            .child(format!(
                                "Skipped {} selected item(s) that are not groups linked to a design block.",
                                dlg.skipped_no_link
                            )),
                    )
                })
                .when(!dlg.failures.is_empty(), |d| {
                    let mut list_box = div()
                        .id("db-apply-summary-list")
                        .flex_1()
                        .min_h_0()
                        .max_h(px(280.))
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .bg(theme.bg())
                        .border_1()
                        .border_color(theme.line());
                    list_box = list_box.child(
                        div()
                            .text_size(px(11.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text())
                            .child("The following groups could not be processed:"),
                    );
                    for (gname, reason) in &dlg.failures {
                        let shown = if gname.trim().is_empty() {
                            "(unnamed group)"
                        } else {
                            gname.as_str()
                        };
                        list_box = list_box.child(
                            div()
                                .text_size(px(11.))
                                .text_color(theme.text())
                                .child(format!("• {shown}: {reason}")),
                        );
                    }
                    d.child(list_box)
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .flex()
                        .justify_end()
                        .pt_2()
                        .child(
                            div()
                                .id("db-apply-summary-ok")
                                .px_3()
                                .py_1()
                                .bg(theme.accent())
                                .border_1()
                                .border_color(theme.accent())
                                .cursor_pointer()
                                .text_size(px(11.))
                                .text_color(theme.bg())
                                .on_click(move |_, w, cx| {
                                    cb_ok(DesignBlockPanelAction::CloseApplySummary, w, cx)
                                })
                                .child("OK"),
                        ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn stale_apply_layout_completion_does_not_close_newer_run_progress() {
        let mut st = DesignBlockPanelState::default();
        let (t1, c1, p1) = st.begin_apply_layout(3);
        assert!(st.apply_progress.is_some());
        p1.store(2, Ordering::Relaxed);
        assert_eq!(st.apply_progress.as_ref().unwrap().current(), 2);

        st.cancel_apply_layout();
        assert!(c1.load(Ordering::Relaxed));
        assert!(st.apply_progress.is_none());

        let (t2, _c2, p2) = st.begin_apply_layout(4);
        assert!(st.apply_progress.is_some());
        p2.store(3, Ordering::Relaxed);
        assert_eq!(st.apply_progress.as_ref().unwrap().current(), 3);

        // Stale run 1 finishes late: must return None and leave run 2's progress intact.
        assert_eq!(st.finish_apply_layout(t1, true), None);
        assert!(st.apply_progress.is_some());
        assert_eq!(st.apply_progress.as_ref().unwrap().total, 4);
        assert_eq!(st.apply_progress.as_ref().unwrap().current(), 3);

        // Run 2 finishes normally.
        assert_eq!(st.finish_apply_layout(t2, false), Some(true));
        assert!(st.apply_progress.is_none());
    }

    #[test]
    fn slow_background_refresh_and_preview_drop_stale_results() {
        let mut state = DesignBlockPanelState::default();
        let gen1 = state.begin_refresh();
        assert!(state.loading_catalog);

        // Simulate a slow library read on a worker thread while a newer refresh starts.
        let handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            (gen1, DesignBlockCatalog::default())
        });

        let gen2 = state.begin_refresh();
        assert_ne!(gen1, gen2);
        let applied_new = state.finish_refresh(gen2, DesignBlockCatalog::default(), EditorMode::Schematic);
        assert!(applied_new);
        assert!(!state.loading_catalog);

        // When the slow worker finishes, its stale generation is dropped.
        let (stale_gen, stale_cat) = handle.join().unwrap();
        let applied_stale = state.finish_refresh(stale_gen, stale_cat, EditorMode::Schematic);
        assert!(!applied_stale);

        // Same generation guard for async preview results.
        let p1 = PathBuf::from("/tmp/a.kicad_sch");
        let p2 = PathBuf::from("/tmp/b.kicad_sch");
        state.preview_gen = 10;
        assert!(!state.finish_preview(9, p1, Err("stale".into())));
        assert!(state.finish_preview(10, p2, Err("current".into())));
        assert!(matches!(state.current_preview(), Some(Err(e)) if e == "current"));
    }

    #[test]
    fn properties_dialog_focus_typing_rename_flag_overwrite_reset_and_drop_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let lib = tmp.path().join("Demo.kicad_blocks");
        let dir = lib.join("StageA.kicad_block");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("StageA.json"), r#"{"description":"orig","keywords":"k1","fields":{"A":"1"}}"#).unwrap();
        let entry = super::super::design_block_io::load_block_entry("Demo", "StageA", dir, false);

        let mut dlg = BlockPropertiesDialog::open_fresh(lib, &entry).unwrap();
        assert!(!dlg.is_renaming());
        assert_eq!(dlg.focus, BlockPropFocus::Name);
        assert_eq!(dlg.key("", false, Some("2")), None);
        assert_eq!(dlg.name, "StageA2");
        assert!(dlg.is_renaming());

        // Confirm overwrite for "StageA2", then change name -> allow_overwrite MUST reset!
        dlg.needs_overwrite_confirm = true;
        dlg.allow_overwrite = true;
        dlg.overwrite_target_name = Some("StageA2".into());
        assert!(dlg.to_request().allow_overwrite);

        dlg.key("", false, Some("3"));
        assert_eq!(dlg.name, "StageA23");
        assert!(!dlg.allow_overwrite);
        assert!(!dlg.needs_overwrite_confirm);
        assert!(!dlg.to_request().allow_overwrite);

        dlg.key("tab", false, None);
        assert_eq!(dlg.focus, BlockPropFocus::Keywords);
        assert_eq!(dlg.key("enter", false, None), Some(true));
        assert_eq!(dlg.key("escape", false, None), Some(false));

        let mut panel = DesignBlockPanelState::default();
        panel.preview_gen = 4;
        panel.loading_preview = true;
        panel.drop_preview();
        assert_eq!(panel.preview_gen, 5);
        assert!(!panel.loading_preview);
        assert!(panel.current_preview().is_none());
    }

    #[test]
    fn save_sheet_dialog_key_handling_and_update_readonly_name() {
        let mut dlg = BlockSaveSheetDialog {
            is_update: false,
            lib_dir: PathBuf::from("/tmp/lib.kicad_blocks"),
            lib_name: "Demo".into(),
            name: "Reg".into(),
            description: String::new(),
            keywords: String::new(),
            fields: vec![("Author".into(), "Alex".into())],
            source: SaveBlockSource::ActiveSheet {
                path: PathBuf::from("/tmp/SubA.kicad_sch"),
                copy: Some("/root/sheet1".into()),
            },
            focus: BlockPropFocus::Name,
            overwrite_prompt: None,
            allow_overwrite: true,
            expected_stamp: None,
            damaged_meta: false,
            replace_damaged: false,
            external_conflict: false,
            busy: false,
            missing_subsheets: None,
            accepted_missing_subsheets: std::collections::BTreeSet::new(),
            warnings: Vec::new(),
            error: None,
        };
        // Typing in Name resets allow_overwrite so a new name cannot silently overwrite.
        assert!(dlg.key("", Some("2"), false).is_none());
        assert_eq!(dlg.name, "Reg2");
        assert!(!dlg.allow_overwrite);

        // Tab steps Name -> Keywords -> Description -> FieldKey(0) -> FieldValue(0).
        dlg.key("tab", None, false);
        assert_eq!(dlg.focus, BlockPropFocus::Keywords);
        dlg.key("", Some("ldo"), false);
        assert_eq!(dlg.keywords, "ldo");

        // Overwrite prompt intercepts Enter -> SaveSheetConfirmOverwrite and Escape -> SaveSheetCancel.
        dlg.overwrite_prompt = Some("Overwrite?".into());
        assert!(matches!(
            dlg.key("enter", None, false),
            Some(DesignBlockPanelAction::SaveSheetConfirmOverwrite)
        ));
        assert!(matches!(
            dlg.key("escape", None, false),
            Some(DesignBlockPanelAction::SaveSheetCancel)
        ));

        // Missing sub-sheet warning defaults to Cancel on both Enter and Escape, and
        // accepted_missing_subsheets only accepts the exact names that were shown.
        dlg.missing_subsheets = Some(vec!["a.kicad_sch".into()]);
        assert!(matches!(
            dlg.key("enter", None, false),
            Some(DesignBlockPanelAction::SaveSheetCancelMissing)
        ));
        assert!(matches!(
            dlg.key("escape", None, false),
            Some(DesignBlockPanelAction::SaveSheetCancelMissing)
        ));
        for m in dlg.missing_subsheets.take().unwrap() {
            dlg.accepted_missing_subsheets.insert(m);
        }
        assert!(dlg.has_unaccepted_missing(&["a.kicad_sch".into()]) == false);
        assert!(dlg.has_unaccepted_missing(&["a.kicad_sch".into(), "b.kicad_sch".into()]));

        // In Update mode, Name is read-only and skipped by Tab.
        dlg.overwrite_prompt = None;
        dlg.is_update = true;
        dlg.focus = BlockPropFocus::Name;
        dlg.key("", Some("X"), false);
        assert_eq!(dlg.name, "Reg2");
        dlg.key("tab", None, false);
        assert_ne!(dlg.focus, BlockPropFocus::Name);
    }

    #[test]
    fn last_clicked_library_header_wins_over_previous_block_selection() {
        use super::super::design_block_io::DesignBlockLibrary;
        let mut state = DesignBlockPanelState::default();
        state.catalog = DesignBlockCatalog {
            libraries: vec![
                DesignBlockLibrary {
                    name: "LibA".into(),
                    uri: "/tmp/LibA.kicad_blocks".into(),
                    description: String::new(),
                    path: Some(PathBuf::from("/tmp/LibA.kicad_blocks")),
                    missing: false,
                    error: None,
                    blocks: vec![],
                },
                DesignBlockLibrary {
                    name: "LibB".into(),
                    uri: "/tmp/LibB.kicad_blocks".into(),
                    description: String::new(),
                    path: Some(PathBuf::from("/tmp/LibB.kicad_blocks")),
                    missing: false,
                    error: None,
                    blocks: vec![],
                },
            ],
        };
        // Select a block in LibA -> target library is LibA.
        state.select("LibA".into(), "Blk1".into());
        assert_eq!(
            state.target_library_for_save().map(|(n, _)| n),
            Some("LibA".into())
        );
        // Click header of LibB -> selected block clears and target library switches to LibB.
        state.toggle_lib("LibB");
        assert!(state.selected.is_none());
        assert_eq!(
            state.target_library_for_save().map(|(n, _)| n),
            Some("LibB".into())
        );
    }

    #[test]
    fn board_overwrite_preserve_note_distinguishes_save_from_update() {
        let save_note = save_overwrite_preserve_note(true, false);
        assert!(
            save_note.contains("replaced by this dialog")
                && save_note.contains("schematic files")
                && save_note.contains("unknown JSON keys")
                && !save_note.contains("metadata, and other files"),
            "board Save overwrite must warn that metadata is replaced: {save_note}"
        );
        let update_note = save_overwrite_preserve_note(true, true);
        assert!(
            update_note.contains("Existing schematic files, metadata, and other files")
                && !update_note.contains("replaced"),
            "board Update overwrite must confirm metadata is preserved: {update_note}"
        );
        let sch_save_note = save_overwrite_preserve_note(false, false);
        assert!(sch_save_note.contains("replaced by this dialog"));
        let sch_update_note = save_overwrite_preserve_note(false, true);
        assert!(sch_update_note.contains("Existing board files"));
    }

    #[test]
    fn preview_placeholder_label_never_calls_non_empty_block_empty() {
        let with_file = preview_placeholder_label(true);
        assert!(
            !with_file.to_lowercase().contains("empty") && !with_file.to_lowercase().contains("no schematic"),
            "non-empty block with unloaded preview must not claim files are missing: {with_file}"
        );
        assert_eq!(
            preview_placeholder_label(false),
            "Empty block (no schematic or board file)"
        );
    }

    #[test]
    fn content_missing_subsheets_dialog_defaults_to_cancel_on_escape_and_enter() {
        let entry = DesignBlockEntry {
            lib_name: "TestLib".into(),
            name: "VarBlk".into(),
            dir: PathBuf::from("TestLib.kicad_blocks/VarBlk.kicad_block"),
            symlinked: false,
            schematic: Some(PathBuf::from("VarBlk.kicad_sch")),
            board: None,
            metadata_path: PathBuf::from("VarBlk.json"),
            description: String::new(),
            keywords: String::new(),
            fields: vec![],
            raw_fields: serde_json::Map::new(),
            raw_description: None,
            raw_keywords: None,
            extra_json: serde_json::Map::new(),
            metadata_error: None,
        };
        let dlg = PendingContentMissingDialog {
            entry,
            name: "VarBlk".into(),
            path: PathBuf::from("demo.kicad_sch"),
            clip: String::new(),
            anchor: [0.0, 0.0],
            linked_sheets: 0,
            missing_direct_sheets: 1,
            left: vec![],
            group_skipped_old_format: false,
            missing_files: vec!["${BLOCKS}/sub.kicad_sch".into()],
        };
        assert!(matches!(
            dlg.key("escape"),
            Some(DesignBlockPanelAction::ContentMissingCancel)
        ));
        assert!(matches!(
            dlg.key("enter"),
            Some(DesignBlockPanelAction::ContentMissingCancel)
        ));
        assert!(dlg.key("a").is_none());
    }
}
