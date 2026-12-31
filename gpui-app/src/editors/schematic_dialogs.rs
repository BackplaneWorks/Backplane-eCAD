//! Schematic Editor dialogs & tools:
//! - Annotate Schematic dialog (scope, sort order, numbering strategy, live preview)
//! - Interactive BOM Editor (hierarchical extraction, natural ref sorting, DNP toggle, CSV export)
//! - Update PCB from Schematic (`F8`) & Back-Annotation dialog (live schematic↔PCB diff preview)
//! - SPICE Simulation Runner & GPUI Waveform Viewer (`ngspice -b` integration)

use std::cell::RefCell;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use gpui::{
    App, Bounds, ContentMask, MouseButton, PathBuilder, Pixels, ScrollDelta, ScrollWheelEvent,
    SharedString, Window, canvas, div, point, prelude::*, px, rgb, rgba,
};

use super::schematic_hierarchy::HierarchyTree;
use super::sexpr::{self, Sexpr};
use crate::engine::{Annotation, Numbering, UpdateKind, UpdateLine, UpdateOptions};
use crate::theme::Theme;
use crate::ui::icons::{Icon, icon};

// ============================================================================
// 1. Annotate Schematic Dialog
// ============================================================================

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnnotateScope {
    #[default]
    EntireSchematic,
    CurrentSheetOnly,
}

impl AnnotateScope {
    pub fn label(self) -> &'static str {
        match self {
            Self::EntireSchematic => "Entire schematic",
            Self::CurrentSheetOnly => "Current sheet only",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnnotateOrder {
    #[default]
    LeftToRight,
    TopToBottom,
}

impl AnnotateOrder {
    pub fn label(self) -> &'static str {
        match self {
            Self::LeftToRight => "Sort by X (left → right)",
            Self::TopToBottom => "Sort by Y (top → bottom)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AnnotateNumbering {
    #[default]
    KeepExisting,
    ResetAll,
    SheetBased100,
}

impl AnnotateNumbering {
    pub fn label(self) -> &'static str {
        match self {
            Self::KeepExisting => "Keep existing annotations",
            Self::ResetAll => "Reset existing annotations",
            Self::SheetBased100 => "Reset, start at sheet × 100",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnnotateDialogState {
    pub is_open: bool,
    pub scope: AnnotateScope,
    pub order: AnnotateOrder,
    pub numbering: AnnotateNumbering,
    pub start_index: u32,
    /// What the engine would do with these choices.
    pub plan: Annotation,
    /// Other sheets that Annotate writes to disk, by file name.
    pub elsewhere: Vec<String>,
    pub status_message: Option<String>,
}

impl Default for AnnotateDialogState {
    fn default() -> Self {
        Self {
            is_open: false,
            scope: AnnotateScope::EntireSchematic,
            order: AnnotateOrder::LeftToRight,
            numbering: AnnotateNumbering::KeepExisting,
            start_index: 1,
            plan: Annotation::default(),
            elsewhere: Vec::new(),
            status_message: None,
        }
    }
}

/// The list shows this many changes; the count under it tells of all.
const SHOWN: usize = 400;

impl AnnotateDialogState {
    /// The choices as the engine takes them. `sheet` is the path of uuids of the sheet on screen.
    pub fn numbering(&self, sheet: Option<String>) -> Numbering {
        Numbering {
            sheet: if self.scope == AnnotateScope::CurrentSheetOnly { sheet } else { None },
            by_y: self.order == AnnotateOrder::TopToBottom,
            reset: self.numbering != AnnotateNumbering::KeepExisting,
            by_page: self.numbering == AnnotateNumbering::SheetBased100,
            algo: None,
            recursive: false,
            start: self.start_index,
        }
    }

    /// What Annotate will do, for the line beside its button.
    pub fn summary(&self) -> String {
        let n = self.plan.changes.len();
        let mut out = format!("{n} of {} references change.", self.plan.checked);
        if n > SHOWN {
            out += &format!(" The first {SHOWN} are listed.");
        }
        if !self.elsewhere.is_empty() {
            out += &format!(" Saves now, and Undo does not cover: {}.", self.elsewhere.join(", "));
        }
        for w in &self.plan.warnings {
            out += &format!(" {w}.");
        }
        out
    }
}

fn sym_prop(sym: &Sexpr, key: &str) -> String {
    sym.all("property")
        .find(|p| p.arg(0) == key)
        .map(|p| p.arg(1))
        .unwrap_or_default()
}

fn split_ref_prefix(reference: &str) -> (&str, Option<u32>) {
    let split_at = reference
        .find(|c: char| c.is_ascii_digit() || c == '?')
        .unwrap_or(reference.len());
    let prefix = &reference[..split_at];
    let suffix = &reference[split_at..];
    let num = suffix.parse::<u32>().ok();
    (prefix, num)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnnotateAction {
    Close,
    SetScope(AnnotateScope),
    SetOrder(AnnotateOrder),
    SetNumbering(AnnotateNumbering),
    ApplyAnnotate,
}

pub type AnnotateCallback = Rc<dyn Fn(AnnotateAction, &mut Window, &mut App)>;

pub fn render_annotate_dialog(
    state: &AnnotateDialogState,
    theme: &Theme,
    on_action: &AnnotateCallback,
) -> impl IntoElement {
    let cb_close = on_action.clone();
    let cb_apply = on_action.clone();

    let chip = |label: &'static str, active: bool, action: AnnotateAction| {
        let cb = on_action.clone();
        div()
            .px_2()
            .py(px(3.0))
            .cursor_pointer()
            .bg(if active { theme.active() } else { theme.raise() })
            .border_1()
            .border_color(if active { theme.accent() } else { theme.line() })
            .text_size(px(10.0))
            .text_color(if active { theme.text() } else { theme.dim() })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cb(action.clone(), window, cx);
            })
            .child(label)
    };

    let mut preview_list = div()
        .id("annotate-preview-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .bg(theme.bg())
        .border_1()
        .border_color(theme.line());

    if state.plan.changes.is_empty() {
        preview_list = preview_list.child(
            div()
                .px_3()
                .py_3()
                .text_size(px(11.0))
                .text_color(if state.status_message.is_some() { theme.warn() } else { theme.ok() })
                .child(if state.status_message.is_some() {
                    "Nothing to show."
                } else {
                    "Every symbol already has the number these choices give it."
                }),
        );
    } else {
        for row in state.plan.changes.iter().take(SHOWN) {
            preview_list = preview_list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py(px(3.0))
                    .border_b_1()
                    .border_color(theme.panel())
                    .text_size(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(
                                div()
                                    .text_color(theme.warn())
                                    .child(SharedString::from(format!(
                                        "{} → {}",
                                        row.old, row.new
                                    ))),
                            )
                            .child(
                                div()
                                    .text_color(theme.text())
                                    .child(SharedString::from(row.value.clone())),
                            ),
                    )
                    .child(
                        div()
                            .text_color(theme.faint())
                            .child(SharedString::from(row.sheet.clone())),
                    ),
            );
        }
    }

    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .bg(theme.overlay_backdrop())
        .child(
            div()
                .w(px(540.0))
                .h(px(420.0))
                .flex()
                .flex_col()
                .bg(theme.panel())
                .border_1()
                .border_color(theme.rule())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .bg(theme.raise())
                        .border_b_1()
                        .border_color(theme.line())
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .text_size(px(12.0))
                                .text_color(theme.text())
                                .child(icon(Icon::Annotate).size(px(15.0)).text_color(theme.accent()))
                                .child("Annotate Schematic"),
                        )
                        .child(
                            div()
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(theme.dim())
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cb_close(AnnotateAction::Close, window, cx);
                                })
                                .child("Esc"),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .p_3()
                        .gap_2()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_1()
                                .child(chip(
                                    AnnotateScope::EntireSchematic.label(),
                                    state.scope == AnnotateScope::EntireSchematic,
                                    AnnotateAction::SetScope(AnnotateScope::EntireSchematic),
                                ))
                                .child(chip(
                                    AnnotateScope::CurrentSheetOnly.label(),
                                    state.scope == AnnotateScope::CurrentSheetOnly,
                                    AnnotateAction::SetScope(AnnotateScope::CurrentSheetOnly),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_1()
                                .child(chip(
                                    AnnotateOrder::LeftToRight.label(),
                                    state.order == AnnotateOrder::LeftToRight,
                                    AnnotateAction::SetOrder(AnnotateOrder::LeftToRight),
                                ))
                                .child(chip(
                                    AnnotateOrder::TopToBottom.label(),
                                    state.order == AnnotateOrder::TopToBottom,
                                    AnnotateAction::SetOrder(AnnotateOrder::TopToBottom),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .gap_1()
                                .child(chip(
                                    AnnotateNumbering::KeepExisting.label(),
                                    state.numbering == AnnotateNumbering::KeepExisting,
                                    AnnotateAction::SetNumbering(AnnotateNumbering::KeepExisting),
                                ))
                                .child(chip(
                                    AnnotateNumbering::ResetAll.label(),
                                    state.numbering == AnnotateNumbering::ResetAll,
                                    AnnotateAction::SetNumbering(AnnotateNumbering::ResetAll),
                                ))
                                .child(chip(
                                    AnnotateNumbering::SheetBased100.label(),
                                    state.numbering == AnnotateNumbering::SheetBased100,
                                    AnnotateAction::SetNumbering(AnnotateNumbering::SheetBased100),
                                )),
                        )
                        .child(preview_list),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_3()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .bg(theme.raise())
                        .border_t_1()
                        .border_color(theme.line())
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(10.0))
                                .text_color(theme.dim())
                                .child(SharedString::from(
                                    state
                                        .status_message
                                        .clone()
                                        .unwrap_or_else(|| {
                                            state.summary()
                                        }),
                                )),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px_3()
                                .py_1()
                                .bg(theme.accent())
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(theme.on_accent())
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cb_apply(AnnotateAction::ApplyAnnotate, window, cx);
                                })
                                .child("Annotate"),
                        ),
                ),
        )
}

// ============================================================================
// 3. Update PCB from Schematic (F8) & Back-Annotation Dialog
// ============================================================================

#[derive(Debug, Clone)]
pub struct UpdatePcbDialogState {
    pub is_open: bool,
    /// When `Some`, the dialog imports a standalone KiCad `.net` file (`pcbnew.EditorControl.importNetlist`)
    /// rather than syncing from the live schematic.
    pub netlist_path: Option<PathBuf>,
    pub options: UpdateOptions,
    /// True when the current preview plan creates at least one new board group with a design-block link.
    pub has_new_linked_groups: bool,
    /// What the engine would do with these choices.
    pub lines: Vec<UpdateLine>,
    pub warnings: Vec<String>,
    /// Why there is no list, or why it was not carried out.
    pub status: Option<String>,
}

impl Default for UpdatePcbDialogState {
    fn default() -> Self {
        let options = UpdateOptions { replace: true, ..Default::default() };
        Self {
            is_open: false,
            netlist_path: None,
            options,
            has_new_linked_groups: false,
            lines: vec![],
            warnings: vec![],
            status: None,
        }
    }
}

impl UpdatePcbDialogState {
    /// The outcome in one line, for beside the button.
    pub fn summary(&self) -> String {
        let count = |kind| self.lines.iter().filter(|l| l.kind == kind).count();
        let said: Vec<String> = [
            (UpdateKind::Add, "added"),
            (UpdateKind::Remove, "removed"),
            (UpdateKind::Replace, "exchanged"),
            (UpdateKind::Change, "changed"),
            (UpdateKind::Net, if count(UpdateKind::Net) == 1 { "net renamed" } else { "nets renamed" }),
        ]
        .into_iter()
        .map(|(kind, word)| (count(kind), word))
        .filter(|c| c.0 > 0)
        .map(|(n, word)| format!("{n} {word}"))
        .collect();
        if said.is_empty() {
            return "Nothing to change.".into();
        }
        let will_apply_blocks = self.netlist_path.is_none()
            && self.options.transfer_groups
            && self.options.apply_design_block_layouts
            && self.has_new_linked_groups;
        if will_apply_blocks {
            format!("{}. One step to undo, block layouts are a second step.", said.join(", "))
        } else {
            format!("{}. One step to undo.", said.join(", "))
        }
    }
}

fn kind_label(kind: UpdateKind) -> &'static str {
    match kind {
        UpdateKind::Add => "ADD",
        UpdateKind::Remove => "DEL",
        UpdateKind::Replace => "SWAP",
        UpdateKind::Change => "UPD",
        UpdateKind::Net => "NET",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePcbAction {
    Close,
    ToggleRelinkByRef,
    ToggleDeleteExtra,
    ToggleReplaceFootprints,
    ToggleTransferGroups,
    ToggleApplyDesignBlockLayouts,
    RunUpdatePcb,
}

pub type UpdatePcbCallback = Rc<dyn Fn(UpdatePcbAction, &mut Window, &mut App)>;

pub fn render_update_pcb_dialog(
    state: &UpdatePcbDialogState,
    theme: &Theme,
    on_action: &UpdatePcbCallback,
) -> impl IntoElement {
    let cb_close = on_action.clone();
    let cb_update = on_action.clone();

    let toggle = |label: &'static str, checked: bool, action: UpdatePcbAction| {
        let cb = on_action.clone();
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .text_size(px(11.0))
            .text_color(theme.text())
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cb(action.clone(), window, cx);
            })
            .child(
                div()
                    .w(px(12.0))
                    .h(px(12.0))
                    .bg(if checked { theme.accent() } else { theme.bg() })
                    .border_1()
                    .border_color(theme.line()),
            )
            .child(label)
    };

    let mut list = div()
        .id("update-pcb-diff-scroll")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .bg(theme.bg())
        .border_1()
        .border_color(theme.line());

    for warning in &state.warnings {
        list = list.child(
            div()
                .px_2()
                .py(px(3.0))
                .border_b_1()
                .border_color(theme.panel())
                .text_size(px(10.0))
                .text_color(theme.warn())
                .child(SharedString::from(warning.clone())),
        );
    }
    let is_netlist = state.netlist_path.is_some();
    let dialog_title = match &state.netlist_path {
        Some(p) => {
            let file_name = p
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("netlist.net");
            format!("Import Netlist ({file_name})")
        }
        None => "Update PCB from Schematic (F8)".to_string(),
    };
    let empty_match_msg = if is_netlist {
        "The board already matches the netlist."
    } else {
        "The board already matches the schematic."
    };
    if state.lines.is_empty() {
        let (color, words) = match &state.status {
            Some(why) => (theme.warn(), why.clone()),
            None if !state.warnings.is_empty() => (theme.dim(), "Nothing else differs.".into()),
            None => (theme.ok(), empty_match_msg.into()),
        };
        list = list.child(
            div().px_3().py_3().text_size(px(11.0)).text_color(color).child(SharedString::from(words)),
        );
    } else {
        if state.lines.len() > SHOWN {
            list = list.child(
                div()
                    .px_2()
                    .py(px(3.0))
                    .text_size(px(10.0))
                    .text_color(theme.faint())
                    .child(SharedString::from(format!("The first {SHOWN} of {} changes", state.lines.len()))),
            );
        }
        for row in state.lines.iter().take(SHOWN) {
            let color = match row.kind {
                UpdateKind::Add => theme.ok(),
                UpdateKind::Remove => theme.danger(),
                UpdateKind::Replace | UpdateKind::Change => theme.warn(),
                UpdateKind::Net => theme.accent(),
            };
            list = list.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px_2()
                    .py(px(3.0))
                    .border_b_1()
                    .border_color(theme.panel())
                    .text_size(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_w_0()
                            .gap_2()
                            .child(div().w(px(32.0)).text_color(color).flex_none().child(kind_label(row.kind)))
                            .child(
                                div()
                                    .w(px(if row.kind == UpdateKind::Net { 150.0 } else { 56.0 }))
                                    .flex_none()
                                    .text_color(theme.text())
                                    .child(SharedString::from(row.reference.clone())),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(theme.dim())
                                    .child(SharedString::from(row.detail.clone())),
                            ),
                    )
                    .child(
                        div()
                            .text_color(theme.faint())
                            .child(SharedString::from(row.footprint.clone())),
                    ),
            );
        }
    }

    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .bg(theme.overlay_backdrop())
        .child(
            div()
                .w(px(620.0))
                .h(px(440.0))
                .flex()
                .flex_col()
                .bg(theme.panel())
                .border_1()
                .border_color(theme.rule())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .bg(theme.raise())
                        .border_b_1()
                        .border_color(theme.line())
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_2()
                                .text_size(px(12.0))
                                .text_color(theme.text())
                                .child(icon(Icon::UpdatePcb).size(px(15.0)).text_color(theme.accent()))
                                .child(SharedString::from(dialog_title)),
                        )
                        .child(
                            div()
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(theme.dim())
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cb_close(UpdatePcbAction::Close, window, cx);
                                })
                                .child("Esc"),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .p_3()
                        .gap_2()
                        .child(toggle(
                            if is_netlist {
                                "Re-link footprints based on reference designator"
                            } else {
                                "Re-link footprints to schematic symbols based on reference designator"
                            },
                            state.options.relink,
                            UpdatePcbAction::ToggleRelinkByRef,
                        ))
                        .child(toggle(
                            if is_netlist {
                                "Delete footprints not in netlist"
                            } else {
                                "Delete footprints with no symbols"
                            },
                            state.options.delete_extra,
                            UpdatePcbAction::ToggleDeleteExtra,
                        ))
                        .child(toggle(
                            if is_netlist {
                                "Replace footprints with those specified in netlist"
                            } else {
                                "Replace footprints with those specified in schematic"
                            },
                            state.options.replace,
                            UpdatePcbAction::ToggleReplaceFootprints,
                        ))
                        .child(toggle(
                            "Group footprints based on symbol group",
                            state.options.transfer_groups,
                            UpdatePcbAction::ToggleTransferGroups,
                        ))
                        .when(!is_netlist, |d| {
                            let enabled = state.options.transfer_groups;
                            let checked = enabled && state.options.apply_design_block_layouts;
                            let cb = on_action.clone();
                            d.child(
                                div()
                                    .id("update-pcb-apply-db-layouts")
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap_2()
                                    .pl_4()
                                    .when(enabled, |el| el.cursor_pointer())
                                    .text_size(px(11.0))
                                    .text_color(if enabled { theme.text() } else { theme.dim() })
                                    .tooltip(crate::ui::tooltip(
                                        "For each new group created from a design block, apply the block's saved footprint placement and routing automatically.",
                                        None,
                                        *theme,
                                    ))
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        if enabled {
                                            cb(
                                                UpdatePcbAction::ToggleApplyDesignBlockLayouts,
                                                window,
                                                cx,
                                            );
                                        }
                                    })
                                    .child(
                                        div()
                                            .w(px(12.0))
                                            .h(px(12.0))
                                            .bg(if checked { theme.accent() } else { theme.bg() })
                                            .border_1()
                                            .border_color(theme.line()),
                                    )
                                    .child("Apply design block layouts to new groups"),
                            )
                        })
                        .child(list),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .bg(theme.raise())
                        .border_t_1()
                        .border_color(theme.line())
                        .gap_3()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(10.0))
                                .text_color(if state.status.is_some() { theme.warn() } else { theme.dim() })
                                .child(SharedString::from(state.status.clone().unwrap_or_else(|| state.summary()))),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px_3()
                                .py_1()
                                .bg(if state.lines.is_empty() { theme.line() } else { theme.accent() })
                                .when(!state.lines.is_empty(), |d| d.cursor_pointer())
                                .text_size(px(11.0))
                                .text_color(if state.lines.is_empty() { theme.dim() } else { theme.on_accent() })
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cb_update(UpdatePcbAction::RunUpdatePcb, window, cx);
                                })
                                .child(if is_netlist { "Import Netlist" } else { "Update PCB" }),
                        ),
                ),
        )
}

// ============================================================================
// 4. SPICE Simulation Runner & GPUI Waveform Viewer (ngspice)
// ============================================================================

mod analyses;
mod safe_deck;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpiceAnalysis {
    Batch(analyses::Kind),
    OperatingPoint,
    #[default]
    Transient,
    AcSweep,
    DcSweep,
}

impl SpiceAnalysis {
    pub fn label(self) -> &'static str {
        match self {
            Self::OperatingPoint => "OP (DC)",
            Self::Transient => "TRAN",
            Self::AcSweep => "AC (Bode)",
            Self::DcSweep => "DC Sweep",
            Self::Batch(kind) => kind.names().2,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SpiceWaveform {
    pub name: String,
    pub x_label: String,
    pub x: Vec<f64>,
    pub y: Vec<f64>,
    /// Phase in degrees (`-180..=180`) for complex AC waveforms; empty for real TRAN/DC waveforms.
    pub phase_deg: Vec<f64>,
    pub color: u32,
    pub visible: bool,
}

impl SpiceWaveform {
    pub fn is_complex(&self) -> bool {
        !self.phase_deg.is_empty() && self.phase_deg.len() == self.y.len()
    }

    pub fn mag_db(mag: f64) -> f64 {
        20.0 * mag.max(1e-12).log10()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TunableComponent {
    pub refdes: String,
    pub nominal: f64,
    pub unit: &'static str,
}

/// The place on the whole X range of a place on the part that is zoomed to.
fn from_view(frac: f64, x0: f64, x1: f64) -> f64 {
    (x0 + frac * (x1 - x0)).clamp(0.0, 1.0)
}
/// The other way around. `None` if it is outside of that part.
fn to_view(frac: f64, x0: f64, x1: f64) -> Option<f64> {
    let at = (frac - x0) / (x1 - x0).max(1e-12);
    (-1e-9..=1.0 + 1e-9).contains(&at).then(|| at.clamp(0.0, 1.0))
}

/// Stashed transmission trace record preserved across Smith Chart toggles and `.wbk` reloads
/// (`simulator_frame_ui.cpp:4270-4283, 4678-4688`).
#[derive(Debug, Clone, PartialEq, Eq)]
struct SmithStashedTrace {
    vector: String,
    name: String,
    base_type: i64,
}

#[derive(Debug, Clone)]
struct SpicePlotUi {
    cursors_enabled: bool,
    /// Where the cursors are on the whole X range, not on the part that is zoomed to, so that they stay at
    /// their time or frequency.
    c1_frac: f64,
    c2_frac: f64,
    active_cursor: u8,
    show_phase: bool,
    show_legend: bool,
    dotted_secondary: bool,
    dark_mode_plots: bool,
    show_tuner: bool,
    show_probes: bool,
    show_netlist: bool,
    show_console: bool,
    show_side_panel: bool,
    tuner_overrides: Vec<(String, f64)>,
    /// Component refs explicitly picked via `eeschema.Simulation.tune` (focused/highlighted in the
    /// Tuner panel without modifying `tuner_overrides` until the user adjusts a value).
    selected_tuners: Vec<String>,
    custom_probes: Vec<String>,
    /// Pre-Run picked single current probes (`I(<ref>)`) awaiting resolution against the first
    /// exported deck. Scoped to picker entries so loaded workbook currents like `I(Q1:c)` or
    /// `I(V1)` beside `RV1` are never dropped or prefix-retargeted.
    pending_current_probes: Vec<String>,
    plot_x_range: Option<(f64, f64)>,
    plot_y_range: Option<(f64, f64)>,
    /// Normalized display-X zoom window `[0.0, 1.0]` (linear for TRAN/DC, log10 for AC Bode).
    view_x0: f64,
    view_x1: f64,
    /// Normalized display-Y zoom window `[0.0, 1.0]` (`common.Control.zoomInVertically` / `zoomOutVertically`).
    view_y0: f64,
    view_y1: f64,
    /// Live hover tracking crosshair (`eeschema.Simulator.toggleTrackCursor`, `simulator_control.cpp:790`).
    track_cursor: bool,
    /// Last hovered normalized full-X position when `track_cursor` is enabled.
    hover_x_frac: Option<f64>,
    /// Bounded zoom history stacks `(x0, x1, y0, y1)` (`common.Control.undoZoom` / `redoZoom`, `mathplot.cpp:2025-2065`).
    zoom_undo_stack: Vec<(f64, f64, f64, f64)>,
    zoom_redo_stack: Vec<(f64, f64, f64, f64)>,
    /// Timestamp and axis (`false` = X, `true` = Y) of the last scroll-wheel / trackpad zoom
    /// event for 300 ms same-axis undo coalescing.
    last_scroll_zoom_at: Option<std::time::Instant>,
    last_scroll_zoom_y: bool,
    /// Last CSV export status `(is_ok, message)`.
    export_notice: Option<(bool, String)>,
    /// Smith chart mode for S-parameter (`.sp`) runs (`eeschema.Simulator.toggleSmithChart`,
    /// KiCad 17.4 `simulator_frame_ui.cpp:4911-5025`).
    smith_mode: bool,
    smith_zoom: f64,
    smith_pan: (f64, f64),
    /// Transmission traces (`S_i_j`, `i != j`) hidden while in Smith mode so leaving Smith mode
    /// restores them cleanly.
    smith_stashed_traces: Vec<SmithStashedTrace>,
}

const MAX_ZOOM_HISTORY: usize = 64;
const SCROLL_ZOOM_MERGE_WINDOW: Duration = Duration::from_millis(300);

impl SpicePlotUi {
    fn apply_zoom_xy(&mut self, nx0: f64, nx1: f64, ny0: f64, ny1: f64) -> bool {
        if (nx0 - self.view_x0).abs() < 1e-9
            && (nx1 - self.view_x1).abs() < 1e-9
            && (ny0 - self.view_y0).abs() < 1e-9
            && (ny1 - self.view_y1).abs() < 1e-9
        {
            return false;
        }
        if self.zoom_undo_stack.len() >= MAX_ZOOM_HISTORY {
            self.zoom_undo_stack.remove(0);
        }
        self.zoom_undo_stack
            .push((self.view_x0, self.view_x1, self.view_y0, self.view_y1));
        self.zoom_redo_stack.clear();
        self.last_scroll_zoom_at = None;
        self.view_x0 = nx0;
        self.view_x1 = nx1;
        self.view_y0 = ny0;
        self.view_y1 = ny1;
        true
    }

    fn apply_zoom_x(&mut self, nx0: f64, nx1: f64) -> bool {
        self.apply_zoom_xy(nx0, nx1, self.view_y0, self.view_y1)
    }

    fn apply_zoom_y(&mut self, ny0: f64, ny1: f64) -> bool {
        self.apply_zoom_xy(self.view_x0, self.view_x1, ny0, ny1)
    }

    fn apply_fit(&mut self) -> bool {
        self.apply_zoom_xy(0.0, 1.0, 0.0, 1.0)
    }

    /// Toggle Smith chart mode, stashing transmission traces (`S_i_j`, `i != j`) on enter and
    /// restoring them on exit (including when leaving Smith mode before Run after loading a
    /// workbook saved in Smith mode). Shared by the toolbar button and `SpiceSimState::toggle_smith_chart`.
    fn toggle_smith_mode(&mut self, mut waveforms: Option<&mut [SpiceWaveform]>) -> bool {
        if !self.smith_mode {
            self.smith_stashed_traces.clear();
            let mut stashed_names: Vec<String> = Vec::new();
            if let Some(wfs) = waveforms.as_deref_mut() {
                for wf in wfs.iter_mut() {
                    if wf.visible && !is_smith_reflection_trace(&wf.name) {
                        stashed_names.push(wf.name.clone());
                        self.smith_stashed_traces.push(SmithStashedTrace {
                            vector: wf.name.clone(),
                            name: wf.name.clone(),
                            base_type: 0,
                        });
                        wf.visible = false;
                    }
                }
            }
            // Also stash any transmission probes in `custom_probes` not already stashed from waveforms,
            // skipping any probe whose plotted waveform was already explicitly hidden (`!wf.visible`)
            // so unticked transmission traces stay hidden across Smith on -> off.
            let mut kept_probes = Vec::with_capacity(self.custom_probes.len());
            for p in &self.custom_probes {
                if !is_smith_reflection_trace(p) {
                    let plotted_hidden = waveforms.as_deref().is_some_and(|wfs| {
                        wfs.iter()
                            .any(|w| !w.visible && w.name.eq_ignore_ascii_case(p))
                    });
                    if !plotted_hidden
                        && !self
                            .smith_stashed_traces
                            .iter()
                            .any(|s| s.vector.eq_ignore_ascii_case(p))
                    {
                        self.smith_stashed_traces.push(SmithStashedTrace {
                            vector: p.clone(),
                            name: p.clone(),
                            base_type: 0,
                        });
                    }
                    if !plotted_hidden {
                        stashed_names.push(p.clone());
                    } else {
                        kept_probes.push(p.clone());
                    }
                } else {
                    kept_probes.push(p.clone());
                }
            }
            if !stashed_names.is_empty() && !self.custom_probes.is_empty() {
                self.custom_probes = kept_probes;
            }
            self.smith_mode = true;
            true
        } else {
            let stashed = std::mem::take(&mut self.smith_stashed_traces);
            if let Some(wfs) = waveforms.as_deref_mut() {
                for wf in wfs.iter_mut() {
                    if stashed.iter().any(|s| s.vector.eq_ignore_ascii_case(&wf.name)) {
                        wf.visible = true;
                    }
                }
            }
            if !self.custom_probes.is_empty() || waveforms.as_deref().is_none_or(|w| w.is_empty()) {
                for s in &stashed {
                    if !self
                        .custom_probes
                        .iter()
                        .any(|p| p.eq_ignore_ascii_case(&s.vector))
                    {
                        self.custom_probes.push(s.vector.clone());
                    }
                }
            }
            self.smith_mode = false;
            false
        }
    }

    /// Proportional scroll-wheel / trackpad zoom (`factor = 0.75^(clamp(dy, -72, 72) / 24)`):
    /// one standard 24 px wheel notch gives exact 0.75, while rapid trackpad pixel events within
    /// `SCROLL_ZOOM_MERGE_WINDOW` (300 ms) coalesce into a single undo step.
    fn apply_scroll_zoom_x_at(
        &mut self,
        anchor: f64,
        dy: f64,
        now: std::time::Instant,
    ) -> bool {
        if dy.abs() < 1e-6 {
            return false;
        }
        let factor = 0.75_f64.powf(dy.clamp(-72.0, 72.0) / 24.0);
        let (nx0, nx1) = zoom_x_window(self.view_x0, self.view_x1, anchor, factor);
        if (nx0 - self.view_x0).abs() < 1e-9 && (nx1 - self.view_x1).abs() < 1e-9 {
            return false;
        }
        let merge = !self.last_scroll_zoom_y
            && self
                .last_scroll_zoom_at
                .is_some_and(|t| now.saturating_duration_since(t) <= SCROLL_ZOOM_MERGE_WINDOW)
            && !self.zoom_undo_stack.is_empty();
        if !merge {
            if self.zoom_undo_stack.len() >= MAX_ZOOM_HISTORY {
                self.zoom_undo_stack.remove(0);
            }
            self.zoom_undo_stack
                .push((self.view_x0, self.view_x1, self.view_y0, self.view_y1));
        }
        self.zoom_redo_stack.clear();
        if merge
            && self.zoom_undo_stack.last().is_some_and(|&(t0, t1, ty0, ty1)| {
                (nx0 - t0).abs() < 1e-9
                    && (nx1 - t1).abs() < 1e-9
                    && (self.view_y0 - ty0).abs() < 1e-9
                    && (self.view_y1 - ty1).abs() < 1e-9
            })
        {
            self.zoom_undo_stack.pop();
            self.last_scroll_zoom_at = None;
        } else {
            self.last_scroll_zoom_at = Some(now);
            self.last_scroll_zoom_y = false;
        }
        self.view_x0 = nx0;
        self.view_x1 = nx1;
        true
    }

    /// Proportional vertical scroll-wheel / trackpad zoom (`Shift+wheel`), zooming `view_y0..view_y1`
    /// around normalized data-Y `anchor_y ∈ [0, 1]` (0 = bottom, 1 = top) with the same 300 ms
    /// same-axis undo-coalescing window as X scroll zoom.
    fn apply_scroll_zoom_y_at(
        &mut self,
        anchor_y: f64,
        dy: f64,
        now: std::time::Instant,
    ) -> bool {
        if dy.abs() < 1e-6 {
            return false;
        }
        let factor = 0.75_f64.powf(dy.clamp(-72.0, 72.0) / 24.0);
        let (ny0, ny1) = zoom_x_window(self.view_y0, self.view_y1, anchor_y, factor);
        if (ny0 - self.view_y0).abs() < 1e-9 && (ny1 - self.view_y1).abs() < 1e-9 {
            return false;
        }
        let merge = self.last_scroll_zoom_y
            && self
                .last_scroll_zoom_at
                .is_some_and(|t| now.saturating_duration_since(t) <= SCROLL_ZOOM_MERGE_WINDOW)
            && !self.zoom_undo_stack.is_empty();
        if !merge {
            if self.zoom_undo_stack.len() >= MAX_ZOOM_HISTORY {
                self.zoom_undo_stack.remove(0);
            }
            self.zoom_undo_stack
                .push((self.view_x0, self.view_x1, self.view_y0, self.view_y1));
        }
        self.zoom_redo_stack.clear();
        if merge
            && self.zoom_undo_stack.last().is_some_and(|&(t0, t1, ty0, ty1)| {
                (self.view_x0 - t0).abs() < 1e-9
                    && (self.view_x1 - t1).abs() < 1e-9
                    && (ny0 - ty0).abs() < 1e-9
                    && (ny1 - ty1).abs() < 1e-9
            })
        {
            self.zoom_undo_stack.pop();
            self.last_scroll_zoom_at = None;
        } else {
            self.last_scroll_zoom_at = Some(now);
            self.last_scroll_zoom_y = true;
        }
        self.view_y0 = ny0;
        self.view_y1 = ny1;
        true
    }

    fn undo_zoom(&mut self) -> bool {
        let Some((prev0, prev1, py0, py1)) = self.zoom_undo_stack.pop() else {
            return false;
        };
        if self.zoom_redo_stack.len() >= MAX_ZOOM_HISTORY {
            self.zoom_redo_stack.remove(0);
        }
        self.zoom_redo_stack
            .push((self.view_x0, self.view_x1, self.view_y0, self.view_y1));
        self.last_scroll_zoom_at = None;
        self.view_x0 = prev0;
        self.view_x1 = prev1;
        self.view_y0 = py0;
        self.view_y1 = py1;
        true
    }

    fn redo_zoom(&mut self) -> bool {
        let Some((next0, next1, ny0, ny1)) = self.zoom_redo_stack.pop() else {
            return false;
        };
        if self.zoom_undo_stack.len() >= MAX_ZOOM_HISTORY {
            self.zoom_undo_stack.remove(0);
        }
        self.zoom_undo_stack
            .push((self.view_x0, self.view_x1, self.view_y0, self.view_y1));
        self.last_scroll_zoom_at = None;
        self.view_x0 = next0;
        self.view_x1 = next1;
        self.view_y0 = ny0;
        self.view_y1 = ny1;
        true
    }

    fn reset_zoom(&mut self) {
        self.view_x0 = 0.0;
        self.view_x1 = 1.0;
        self.view_y0 = 0.0;
        self.view_y1 = 1.0;
        self.hover_x_frac = None;
        self.zoom_undo_stack.clear();
        self.zoom_redo_stack.clear();
        self.last_scroll_zoom_at = None;
    }
}

impl Default for SpicePlotUi {
    fn default() -> Self {
        Self {
            cursors_enabled: false,
            c1_frac: 0.25,
            c2_frac: 0.75,
            active_cursor: 0,
            show_phase: true,
            show_legend: true,
            dotted_secondary: true,
            dark_mode_plots: true,
            show_tuner: false,
            show_probes: false,
            show_netlist: false,
            show_console: false,
            show_side_panel: true,
            tuner_overrides: Vec::new(),
            selected_tuners: Vec::new(),
            custom_probes: Vec::new(),
            pending_current_probes: Vec::new(),
            plot_x_range: None,
            plot_y_range: None,
            view_x0: 0.0,
            view_x1: 1.0,
            view_y0: 0.0,
            view_y1: 1.0,
            track_cursor: false,
            hover_x_frac: None,
            zoom_undo_stack: Vec::new(),
            zoom_redo_stack: Vec::new(),
            last_scroll_zoom_at: None,
            last_scroll_zoom_y: false,
            export_notice: None,
            smith_mode: false,
            smith_zoom: 1.0,
            smith_pan: (0.0, 0.0),
            smith_stashed_traces: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SpiceRunResult {
    pub waveforms: Vec<SpiceWaveform>,
    pub op_values: Vec<(String, f64)>,
    pub raw_log: String,
}

#[derive(Debug, Clone)]
pub struct SpiceSimState {
    pub is_open: bool,
    pub analysis: SpiceAnalysis,
    /// True once the user explicitly clicked an analysis mode button for the current schematic.
    pub analysis_overridden: bool,
    /// Root schematic file that `deck` was exported from (`None` until loaded).
    pub source_schematic: Option<PathBuf>,
    /// Last opened or saved KiCad `.wbk` simulator workbook path for the current schematic.
    pub workbook_path: Option<PathBuf>,
    /// Original bytes and parsed JSON of the opened/saved `.wbk` file so saving patches only
    /// supported fields on `tabs[0]` (preserving extra tabs, measurements, cursors, colors,
    /// `.kicad` options, and `user_defined_signals`) and guards against external edits.
    workbook_snapshot: Option<(Vec<u8>, serde_json::Value)>,
    /// Validated SPICE analysis directive loaded from a `.wbk` workbook (e.g. `.tran 1n 2u`),
    /// preserved across empty decks and `run_spice_simulation` netlist re-exports until the
    /// user switches root or explicitly picks another analysis mode.
    pub workbook_directive: Option<String>,
    /// Original `(analysis, directive)` opened from the current `.wbk` workbook so switching
    /// away and back (e.g. `TRAN -> AC -> TRAN`) restores the workbook's custom directive.
    opened_workbook_directive: Option<(SpiceAnalysis, String)>,
    /// Extra SPICE directives from the workbook's `commands` array that ngspice needs during
    /// simulation (currently `.save ...`, never `.kicad ...`).
    pub workbook_extra_directives: Vec<String>,
    /// User-defined calculated signal expressions (`eeschema.Simulation.editUserDefinedSignals`,
    /// persisted to top-level `user_defined_signals` in `.wbk` workbooks).
    pub user_defined_signals: Vec<String>,
    /// Unmodified SPICE netlist most recently exported for `source_schematic`, used as the clean
    /// base when rebuilding `deck` on `load_workbook_json` and `set_analysis` so workbook-specific
    /// `.option` / `.save` lines never leak across workbooks or duplicate on mode round-trips.
    pub raw_deck: String,
    pub deck: String,
    pub running: bool,
    pub result: Option<SpiceRunResult>,
    /// Analysis mode that produced `result` (kept separate from `analysis` so switching the
    /// dropdown without re-running never mislabels exported CSV/PNG files).
    pub result_analysis: Option<SpiceAnalysis>,
    /// Effective deck string that produced `result`, used to flag stale plots when the user
    /// edits parameters of the same analysis type (e.g. `.tran 1u 1m` -> `.tran 1u 5m`).
    pub result_deck: Option<String>,
    /// Combined stdout + stderr from the most recent `ngspice` invocation (kept on both
    /// success and failure so the simulator console shows warnings and errors).
    pub last_log: String,
    /// Non-fatal warning when `ngspice` exits 0 but returns no plot traces (e.g. missing vector
    /// on a requested sweep while `.op` or `.meas` still produced values).
    pub warning: Option<String>,
    /// Warning recorded when a pre-Run picked current probe (e.g. `I(D1)` for a subcircuit `XD1`)
    /// could not be resolved against the freshly exported deck, preserved across `set_run_outcome`.
    probe_warning: Option<String>,
    pub error: Option<String>,
    probe: SpiceProbe,
    ui: Rc<RefCell<SpicePlotUi>>,
}

#[derive(Debug, Default)]
struct CancelInner {
    cancelled: bool,
    child: Option<Child>,
}

/// Cooperative cancellation token for a running `ngspice` subprocess. Calling `cancel()`
/// synchronously kills and reaps the child if already spawned so quitting or dropping the
/// pane never orphans `ngspice`.
#[derive(Debug, Clone, Default)]
pub struct SpiceCancel(Arc<Mutex<CancelInner>>);

impl SpiceCancel {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(CancelInner::default())))
    }

    pub fn cancel(&self) {
        let child = {
            let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
            guard.cancelled = true;
            guard.child.take()
        };
        if let Some(mut c) = child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).cancelled
    }

    /// Atomically check `cancelled`, spawn `cmd`, and register the child under the same mutex
    /// so `cancel()` can never race between `spawn()` and registration. The lock is released
    /// immediately after registration (before any I/O, sleeping, or waiting).
    fn spawn_and_register(
        &self,
        cmd: &mut Command,
    ) -> Result<Option<(Option<std::process::ChildStdout>, Option<std::process::ChildStderr>)>, std::io::Error> {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if guard.cancelled {
            return Ok(None);
        }
        let mut child = cmd.spawn()?;
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        guard.child = Some(child);
        Ok(Some((stdout, stderr)))
    }

    /// Poll the attached child once. Returns `Ok(Some(status))` on exit, `Ok(None)` if still
    /// running, or `Err(None)` if `cancel()` already took and killed the child.
    fn poll_child(&self) -> Result<Option<std::process::ExitStatus>, Option<std::io::Error>> {
        let mut guard = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if guard.cancelled {
            if let Some(mut c) = guard.child.take() {
                drop(guard);
                let _ = c.kill();
                let _ = c.wait();
            }
            return Err(None);
        }
        let Some(child) = guard.child.as_mut() else {
            return Err(None);
        };
        match child.try_wait() {
            Ok(Some(status)) => {
                guard.child = None;
                Ok(Some(status))
            }
            Ok(None) => Ok(None),
            Err(e) => {
                let taken = guard.child.take();
                drop(guard);
                if let Some(mut c) = taken {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                Err(Some(e))
            }
        }
    }
}

/// Drop guard holding the active `SpiceCancel` token on `KicadBloodPane` so closing the pane
/// or quitting mid-run kills and reaps `ngspice` synchronously (mirroring `EmSim`'s `Drop`).
#[derive(Debug, Default)]
pub struct SpiceRunGuard(Option<SpiceCancel>);

impl SpiceRunGuard {
    pub fn set(&mut self, cancel: SpiceCancel) {
        self.cancel();
        self.0 = Some(cancel);
    }

    pub fn clear(&mut self) {
        self.0 = None;
    }

    pub fn cancel(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel.cancel();
        }
    }
}

impl Drop for SpiceRunGuard {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Full outcome of running `ngspice`, including combined stdout + stderr log even on failure.
#[derive(Debug, Clone)]
pub struct SpiceRunOutcome {
    pub result: Result<SpiceRunResult, String>,
    pub combined_log: String,
    pub warning: Option<String>,
    pub cancelled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SpiceProbe {
    Idle,
    Checking,
    Ready,
    Unavailable,
}

fn no_console(cmd: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// Where a package keeps ngspice, seen from the folder of its programs.
const NGSPICE_BESIDE: [&str; 6] = [
    "",
    "ngspice",
    "ngspice/bin",
    "../Resources/ngspice/bin",
    "../lib/ngspice/bin",
    "../libexec",
];

/// Locate the `ngspice` executable matching `pkg/eeschema/src/sim_run.blood:78-107`:
/// 1. `KICAD_NGSPICE` env var (exact path; fails cleanly if set to a missing file)
/// 2. App-relative bundled locations (`<exe_dir>`, `ngspice`, `ngspice/bin`,
///    `../Resources/ngspice/bin`, `../lib/ngspice/bin`, `../libexec`), then the same of the
///    installed runtime
/// 3. `PATH` and standard platform install directories (`ngspice_con.exe` before `ngspice.exe`
///    on Windows).
pub fn find_ngspice() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().ok();
    let path_dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).filter(|d| !d.as_os_str().is_empty()).collect())
        .unwrap_or_default();
    // What an installed runtime brings comes before the person's PATH.
    let path_dirs: Vec<PathBuf> = kicad_blood_sys::runtime_dirs()
        .iter()
        .flat_map(|dir| NGSPICE_BESIDE.map(|rel| dir.join(rel)))
        .chain(path_dirs)
        .collect();
    let env_override = std::env::var_os("KICAD_NGSPICE")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let win_roots: Vec<PathBuf> = if cfg!(windows) {
        ["ProgramFiles", "ProgramFiles(x86)", "SystemDrive"]
            .into_iter()
            .filter_map(std::env::var_os)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .collect()
    } else {
        Vec::new()
    };
    find_ngspice_with(
        env_override.as_deref(),
        exe.as_deref(),
        &path_dirs,
        &win_roots,
        cfg!(windows),
    )
}

fn find_ngspice_with(
    env_override: Option<&Path>,
    current_exe: Option<&Path>,
    path_dirs: &[PathBuf],
    win_roots: &[PathBuf],
    is_windows: bool,
) -> Result<PathBuf, String> {
    if let Some(p) = env_override {
        if !p.is_absolute() {
            return Err("KICAD_NGSPICE must name an absolute executable path.".into());
        }
        if p.is_file() {
            return Ok(std::fs::canonicalize(p)
                .or_else(|_| std::path::absolute(p))
                .unwrap_or_else(|_| p.to_path_buf()));
        }
        return Err(format!(
            "KICAD_NGSPICE points to a missing file: {}. Clear or update KICAD_NGSPICE.",
            p.display()
        ));
    }

    let mut folders: Vec<PathBuf> = Vec::new();
    if let Some(here) = current_exe.and_then(Path::parent) {
        for rel in NGSPICE_BESIDE {
            folders.push(if rel.is_empty() {
                here.to_path_buf()
            } else {
                here.join(rel)
            });
        }
    }
    folders.extend(path_dirs.iter().cloned());
    if is_windows {
        for root in win_roots {
            for sub in [
                "Spice64/bin",
                "Spice64_dll/bin",
                "ngspice/bin",
                "msys64/ucrt64/bin",
                "msys64/mingw64/bin",
            ] {
                folders.push(root.join(sub));
            }
        }
    } else {
        for std_dir in [
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/opt/local/bin",
            "/usr/bin",
            "/snap/bin",
        ] {
            folders.push(PathBuf::from(std_dir));
        }
    }

    let names: &[&str] = if is_windows {
        &["ngspice_con.exe", "ngspice.exe"]
    } else {
        &["ngspice"]
    };
    for name in names {
        for folder in &folders {
            if !folder.is_absolute() { continue; }
            let cand = folder.join(name);
            if cand.is_file() {
                return Ok(std::fs::canonicalize(&cand).unwrap_or(cand));
            }
        }
    }
    Err("ngspice not found. Repair the Backplane-eCAD runtime or set KICAD_NGSPICE.".into())
}

fn ngspice_command(dir: &Path) -> Result<Command, String> {
    let bin = find_ngspice()?;
    let mut cmd = spice_command_for(&bin);
    cmd.current_dir(dir).env("HOME", dir).env("USERPROFILE", dir)
        .env("SPICE_USERINIT_DIR", dir).env("NGSPICE_INPUT_DIR", dir);
    Ok(cmd)
}

fn spice_command_for(bin: &Path) -> Command {
    let mut cmd = Command::new(bin);
    // Keep the solver installation's spinit and its bundled code models.
    // No inherited search paths, script overrides or dynamic loader settings.
    cmd.env_clear();
    for key in ["SystemRoot", "WINDIR", "TEMP", "TMP", "TMPDIR"] {
        if let Some(value) = std::env::var_os(key) { cmd.env(key, value); }
    }
    if let Some(root) = bin.parent().and_then(Path::parent) {
        let scripts = root.join("share/backplane/spice");
        if scripts.join("spinit").is_file() {
            cmd.env("SPICE_SCRIPTS", scripts);
            for name in ["analog", "digital", "spice2poly", "table", "tlines", "xtradev", "xtraevt"] {
                let model = root.join("lib/ngspice").join(format!("{name}.cm"));
                cmd.env(format!("BP_CM_{name}"), model);
            }
        }
    }
    no_console(&mut cmd);
    cmd
}

fn spice_temp_base() -> PathBuf {
    let dir = std::env::var_os("BP_TMP")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

impl Default for SpiceSimState {
    fn default() -> Self {
        Self {
            is_open: false,
            analysis: SpiceAnalysis::Transient,
            analysis_overridden: false,
            source_schematic: None,
            workbook_path: None,
            workbook_snapshot: None,
            workbook_directive: None,
            opened_workbook_directive: None,
            workbook_extra_directives: Vec::new(),
            user_defined_signals: Vec::new(),
            raw_deck: String::new(),
            deck: String::new(),
            running: false,
            result: None,
            result_analysis: None,
            result_deck: None,
            last_log: String::new(),
            warning: None,
            probe_warning: None,
            error: None,
            probe: SpiceProbe::Idle,
            ui: Rc::new(RefCell::new(SpicePlotUi::default())),
        }
    }
}

pub fn default_rc_demo_deck() -> String {
    r#"* Backplane-eCAD SPICE Deck
V1 in 0 PULSE(0 3.3 0 1u 1u 500u 1m)
R1 in out 1k
C1 out 0 100n
.tran 10u 1m
.print tran v(in) v(out)
.end
"#
    .to_string()
}

const TRACE_PALETTE: &[u32] = &[
    0x76e0c3, 0x60a5fa, 0xfbbf24, 0xf87171, 0xc084fc, 0x4ade80,
    0xf43f5e, 0xea580c, 0x2563eb, 0x84cc16, 0x0d9488, 0xa21caf,
];

fn first_spice_token(line: &str) -> Option<String> {
    line.split_whitespace().next().map(|t| t.to_ascii_lowercase())
}

fn is_other_analysis_token(tok: &str) -> bool {
    analyses::Kind::from_token(tok).is_some()
}

fn is_analysis_or_end_token(tok: &str) -> bool {
    matches!(tok, ".op" | ".tran" | ".ac" | ".dc" | ".sp" | ".print" | ".end")
        || is_other_analysis_token(tok)
}

/// True when a line between a SPICE card and a `+` continuation line is transparently skipped
/// by `ngspice` (blank, `*`, `$`, or `//` full-line comments; `;` breaks continuation).
fn is_spice_continuation_spacer(trimmed: &str) -> bool {
    trimmed.is_empty()
        || trimmed.starts_with('*')
        || trimmed.starts_with('$')
        || trimmed.starts_with("//")
}

/// Detect the primary analysis mode already declared at top level in a SPICE deck.
pub fn detect_deck_analysis(deck: &str) -> Option<SpiceAnalysis> {
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    for line in deck.lines() {
        let Some(tok) = first_spice_token(line) else {
            continue;
        };
        if tok == ".subckt" {
            subckt_depth += 1;
            continue;
        }
        if tok == ".ends" {
            subckt_depth = subckt_depth.saturating_sub(1);
            continue;
        }
        if tok == ".control" {
            control_depth += 1;
            continue;
        }
        if tok == ".endc" {
            control_depth = control_depth.saturating_sub(1);
            continue;
        }
        if subckt_depth > 0 || control_depth > 0 {
            continue;
        }
        match tok.as_str() {
            ".op" => return Some(SpiceAnalysis::OperatingPoint),
            ".tran" => return Some(SpiceAnalysis::Transient),
            ".ac" | ".sp" => return Some(SpiceAnalysis::AcSweep),
            ".dc" => return Some(SpiceAnalysis::DcSweep),
            other if is_other_analysis_token(other) => return spice_analysis_from_line(line),
            _ => {}
        }
    }
    None
}

/// Extract top-level non-ground node names and voltage source names from a SPICE deck,
/// skipping `.subckt ... .ends` and `.control ... .endc` blocks.
pub fn extract_spice_signals_and_sources(deck: &str) -> (Vec<String>, Vec<String>) {
    let mut nodes: Vec<String> = Vec::new();
    let mut seen_nodes: Vec<String> = Vec::new();
    let mut v_sources: Vec<String> = Vec::new();
    let mut seen_sources: Vec<String> = Vec::new();
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;

    let push_node = |raw: &str, nodes: &mut Vec<String>, seen: &mut Vec<String>| {
        let lower = raw.to_ascii_lowercase();
        if lower.is_empty() || lower == "0" || lower == "gnd" || raw.contains('=') {
            return;
        }
        if !seen.iter().any(|s| s == &lower) {
            seen.push(lower);
            nodes.push(raw.to_string());
        }
    };

    for raw_line in deck.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('*') || line.starts_with(';') || line.starts_with('+') {
            continue;
        }
        if line.starts_with('.') {
            if let Some(tok) = first_spice_token(line) {
                match tok.as_str() {
                    ".subckt" => subckt_depth += 1,
                    ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
                    ".control" => control_depth += 1,
                    ".endc" => control_depth = control_depth.saturating_sub(1),
                    _ => {}
                }
            }
            continue;
        }
        if subckt_depth > 0 || control_depth > 0 {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 3 {
            continue;
        }
        let refdes = tokens[0];
        let kind = refdes.chars().next().unwrap_or_default().to_ascii_lowercase();
        if kind == 'v' {
            let lower = refdes.to_ascii_lowercase();
            if !seen_sources.iter().any(|s| s == &lower) {
                seen_sources.push(lower);
                v_sources.push(refdes.to_string());
            }
        }
        match kind {
            'k' => {
                // Mutual inductance: K1 L1 L2 coupling (inductor names, not electrical nodes)
            }
            'x' => {
                // Subcircuit call: Xref n1 n2 ... model [params: k=v ...] [k=v ...]
                let end = tokens
                    .iter()
                    .position(|t| t.contains('=') || t.eq_ignore_ascii_case("params:"))
                    .unwrap_or(tokens.len())
                    .saturating_sub(1);
                for &n in tokens.get(1..end).unwrap_or(&[]) {
                    push_node(n, &mut nodes, &mut seen_nodes);
                }
            }
            'q' | 'j' => {
                for &n in tokens.get(1..4.min(tokens.len())).unwrap_or(&[]) {
                    push_node(n, &mut nodes, &mut seen_nodes);
                }
            }
            // Four-terminal devices: M (MOSFET), E (VCVS), G (VCCS), S (V-switch).
            // Note: F (CCCS), H (CCVS), and W (I-switch) have only 2 node terminals followed
            // by a control voltage-source name and gain/model.
            'm' | 'e' | 'g' | 's' => {
                for &n in tokens.get(1..5.min(tokens.len())).unwrap_or(&[]) {
                    push_node(n, &mut nodes, &mut seen_nodes);
                }
            }
            _ => {
                for &n in tokens.get(1..3.min(tokens.len())).unwrap_or(&[]) {
                    push_node(n, &mut nodes, &mut seen_nodes);
                }
            }
        }
    }
    (nodes, v_sources)
}

fn voltage_source_positive_nodes(deck: &str) -> Vec<String> {
    let mut driven = Vec::new();
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    for raw_line in deck.lines() {
        let line = raw_line.trim();
        if line.starts_with('.') {
            if let Some(tok) = first_spice_token(line) {
                match tok.as_str() {
                    ".subckt" => subckt_depth += 1,
                    ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
                    ".control" => control_depth += 1,
                    ".endc" => control_depth = control_depth.saturating_sub(1),
                    _ => {}
                }
            }
            continue;
        }
        if subckt_depth > 0 || control_depth > 0 {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() >= 3 && tokens[0].starts_with(['v', 'V']) {
            driven.push(tokens[1].to_ascii_lowercase());
        }
    }
    driven
}

fn has_multiple_deck_analyses(deck: &str) -> bool {
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    let mut count = 0usize;
    for line in deck.lines() {
        if let Some(tok) = first_spice_token(line) {
            match tok.as_str() {
                ".subckt" => {
                    subckt_depth += 1;
                    continue;
                }
                ".ends" => {
                    subckt_depth = subckt_depth.saturating_sub(1);
                    continue;
                }
                ".control" => {
                    control_depth += 1;
                    continue;
                }
                ".endc" => {
                    control_depth = control_depth.saturating_sub(1);
                    continue;
                }
                t if subckt_depth == 0 && control_depth == 0 && is_other_analysis_token(t) => {
                    return true;
                }
                _ => {}
            }
        }
        if subckt_depth == 0
            && control_depth == 0
            && spice_analysis_from_line(line).is_some()
        {
            count += 1;
            if count > 1 {
                return true;
            }
        }
    }
    false
}

fn collect_matching_print_cards(deck: &str, analysis: SpiceAnalysis) -> Vec<String> {
    let want = match analysis {
        SpiceAnalysis::OperatingPoint => "op",
        SpiceAnalysis::Transient => "tran",
        SpiceAnalysis::AcSweep => "ac",
        SpiceAnalysis::DcSweep => "dc",
        SpiceAnalysis::Batch(kind) => kind.names().0,
    };
    let lines: Vec<&str> = deck.lines().collect();
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    let mut cards = Vec::new();
    for (idx, &line) in lines.iter().enumerate() {
        let Some(tok) = first_spice_token(line) else {
            continue;
        };
        match tok.as_str() {
            ".subckt" => {
                subckt_depth += 1;
                continue;
            }
            ".ends" => {
                subckt_depth = subckt_depth.saturating_sub(1);
                continue;
            }
            ".control" => {
                control_depth += 1;
                continue;
            }
            ".endc" => {
                control_depth = control_depth.saturating_sub(1);
                continue;
            }
            ".print" if subckt_depth == 0 && control_depth == 0 => {
                let mut physical = vec![line.trim().to_string()];
                let mut logical = strip_spice_inline_comment(line.trim()).trim().to_string();
                for &next in &lines[idx + 1..] {
                    let t = next.trim();
                    if let Some(rest) = t.strip_prefix('+') {
                        physical.push(t.to_string());
                        let clean = strip_spice_inline_comment(rest).trim();
                        if !clean.is_empty() {
                            logical.push(' ');
                            logical.push_str(clean);
                        }
                    } else if is_spice_continuation_spacer(t) {
                        continue;
                    } else {
                        break;
                    }
                }
                let kind = logical.split_whitespace().nth(1);
                if kind.is_some_and(|k| k.eq_ignore_ascii_case(want)) {
                    cards.extend(physical);
                }
            }
            _ => {}
        }
    }
    cards
}

/// Rewrite a SPICE deck's top-level analysis and `.print` directives for the selected
/// `SpiceAnalysis` mode, preserving `.options`, `.subckt`/`.ends`, `.control`/`.endc`,
/// `.model`, and `.include` lines and using real node and voltage-source names from the deck.
pub fn apply_analysis_to_deck(deck: &str, analysis: SpiceAnalysis) -> String {
    if deck.trim().is_empty() {
        return String::new();
    }

    let existing_cmd = find_analysis_command_in_deck(deck, analysis);
    let existing_prints = collect_matching_print_cards(deck, analysis);
    let (nodes, v_sources) = extract_spice_signals_and_sources(deck);
    let want_mode = match analysis {
        SpiceAnalysis::OperatingPoint => "op",
        SpiceAnalysis::Transient => "tran",
        SpiceAnalysis::AcSweep => "ac",
        SpiceAnalysis::DcSweep => "dc",
        SpiceAnalysis::Batch(kind) => kind.names().0,
    };
    let raw_lines: Vec<&str> = deck.lines().collect();
    let mut lines: Vec<String> = Vec::new();
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    let mut skip_cont = false;

    for (idx, &raw_line) in raw_lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if skip_cont {
            if trimmed.starts_with('+') {
                continue;
            }
            if is_spice_continuation_spacer(trimmed) {
                lines.push(raw_line.to_string());
                continue;
            }
            skip_cont = false;
        }
        if let Some(tok) = first_spice_token(raw_line) {
            if tok == ".subckt" {
                subckt_depth += 1;
                lines.push(raw_line.to_string());
                continue;
            }
            if tok == ".ends" {
                subckt_depth = subckt_depth.saturating_sub(1);
                lines.push(raw_line.to_string());
                continue;
            }
            if tok == ".control" {
                control_depth += 1;
                lines.push(raw_line.to_string());
                continue;
            }
            if tok == ".endc" {
                control_depth = control_depth.saturating_sub(1);
                lines.push(raw_line.to_string());
                continue;
            }
            if subckt_depth == 0 && control_depth == 0 {
                if is_analysis_or_end_token(&tok) {
                    skip_cont = true;
                    continue;
                }
                if matches!(tok.as_str(), ".meas" | ".measure") {
                    let mut logical = strip_spice_inline_comment(trimmed).trim().to_string();
                    for &next in &raw_lines[idx + 1..] {
                        let t = next.trim();
                        if let Some(rest) = t.strip_prefix('+') {
                            let clean = strip_spice_inline_comment(rest).trim();
                            if !clean.is_empty() {
                                logical.push(' ');
                                logical.push_str(clean);
                            }
                        } else if is_spice_continuation_spacer(t) {
                            continue;
                        } else {
                            break;
                        }
                    }
                    let meas_kind = logical
                        .split_whitespace()
                        .nth(1)
                        .map(|s| s.to_ascii_lowercase());
                    if let Some(ref k) = meas_kind
                        && matches!(k.as_str(), "tran" | "ac" | "dc" | "op" | "sp" | "noise")
                        && k != want_mode
                    {
                        skip_cont = true;
                        continue;
                    }
                }
            }
        }
        lines.push(raw_line.to_string());
    }

    let print_nodes: Vec<&str> = match analysis {
        SpiceAnalysis::AcSweep => {
            let driven = voltage_source_positive_nodes(deck);
            let non_driven: Vec<&str> = nodes
                .iter()
                .filter(|n| !driven.iter().any(|d| d == &n.to_ascii_lowercase()))
                .take(6)
                .map(String::as_str)
                .collect();
            if !non_driven.is_empty() {
                non_driven
            } else {
                nodes.iter().take(6).map(String::as_str).collect()
            }
        }
        _ => nodes.iter().take(6).map(String::as_str).collect(),
    };

    let print_exprs = print_nodes
        .iter()
        .map(|n| format!("v({n})"))
        .collect::<Vec<_>>()
        .join(" ");

    let push_cmd = |lines: &mut Vec<String>, cmd: &str| {
        for l in cmd.lines() {
            lines.push(l.to_string());
        }
    };

    match analysis {
        SpiceAnalysis::OperatingPoint => {
            push_cmd(&mut lines, existing_cmd.as_deref().unwrap_or(".op"));
            if !existing_prints.is_empty() {
                lines.extend(existing_prints);
            } else {
                let mut op_exprs: Vec<String> =
                    print_nodes.iter().map(|n| format!("v({n})")).collect();
                for src in v_sources.iter().take(6) {
                    op_exprs.push(format!("i({src})"));
                }
                if !op_exprs.is_empty() {
                    lines.push(format!(".print op {}", op_exprs.join(" ")));
                }
            }
        }
        SpiceAnalysis::Transient => {
            push_cmd(&mut lines, existing_cmd.as_deref().unwrap_or(".tran 10u 1m"));
            if !existing_prints.is_empty() {
                lines.extend(existing_prints);
            } else if !print_exprs.is_empty() {
                lines.push(format!(".print tran {print_exprs}"));
            }
        }
        SpiceAnalysis::AcSweep => {
            push_cmd(
                &mut lines,
                existing_cmd.as_deref().unwrap_or(".ac dec 20 10 1Meg"),
            );
            if !existing_prints.is_empty() {
                lines.extend(existing_prints);
            } else if !print_exprs.is_empty() {
                lines.push(format!(".print ac {print_exprs}"));
            }
        }
        SpiceAnalysis::Batch(kind) => push_cmd(&mut lines, existing_cmd.as_deref().unwrap_or(kind.example())),
        SpiceAnalysis::DcSweep => {
            if let Some(cmd) = existing_cmd.as_deref() {
                push_cmd(&mut lines, cmd);
                if !existing_prints.is_empty() {
                    lines.extend(existing_prints);
                } else if !print_exprs.is_empty() {
                    lines.push(format!(".print dc {print_exprs}"));
                }
            } else if let Some(src) = v_sources.first() {
                lines.push(format!(".dc {src} 0 3.3 0.1"));
                if !existing_prints.is_empty() {
                    lines.extend(existing_prints);
                } else if !print_exprs.is_empty() {
                    lines.push(format!(".print dc {print_exprs}"));
                }
            } else {
                lines.push("* No voltage source found for DC sweep".to_string());
            }
        }
    }

    lines.push(".end".to_string());
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

// A noise sweep creates separate spectrum and integrated plots. Distortion
// produces one plot per harmonic. Capture every plot under its own name.
fn batch_plot_deck(deck: &str) -> String {
    let mut lines: Vec<_> = deck.lines().collect();
    let end = lines.iter().position(|l| first_spice_token(l).as_deref() == Some(".end"));
    if let Some(end) = end {
        lines.truncate(end);
    }
    lines.extend([
        ".control", "set noaskquit", "set nomoremode", "run", "foreach p $plots",
        "setplot $p", "echo @@ecad-plot $p", "display", "print all", "end", "quit", ".endc", ".end", "",
    ]);
    lines.join("\n")
}

fn parse_batch_plots(stdout: &str) -> SpiceRunResult {
    let mut result = SpiceRunResult { raw_log: stdout.to_owned(), ..Default::default() };
    for section in stdout.split("@@ecad-plot ").skip(1) {
        let Some((name, data)) = section.split_once('\n') else { continue };
        let name = name.trim();
        if name == "const" {
            continue;
        }
        if name.starts_with("pz") {
            for (signal, value) in analyses::roots(data) {
                result.op_values.push((format!("{name}: {signal}"), value));
            }
            continue;
        }
        let plot = parse_ngspice_output(data);
        for mut wave in plot.waveforms {
            wave.name = format!("{name}: {}", wave.name);
            result.waveforms.push(wave);
        }
        for (signal, value) in plot.op_values {
            result.op_values.push((format!("{name}: {signal}"), value));
        }
    }
    result
}

fn native_plot_analysis(deck: &str) -> Option<&'static str> {
    match detect_deck_analysis(deck) {
        Some(SpiceAnalysis::Batch(kind)) => Some(kind.names().2),
        _ => None,
    }
}

/// Drop top-level `.meas`/`.measure` cards whose analysis type does not match `analysis` and
/// `.four` cards when `analysis != Transient` (along with their `+` continuations), so ngspice
/// never exits 1 or drops tables on single-analysis or workbook-replaced decks.
fn strip_mismatched_meas_and_four(deck: &str, analysis: SpiceAnalysis) -> String {
    let want_mode = if deck_has_sparam_directive(deck) {
        "sp"
    } else {
        match analysis {
            SpiceAnalysis::OperatingPoint => "op",
            SpiceAnalysis::Transient => "tran",
            SpiceAnalysis::AcSweep => "ac",
            SpiceAnalysis::DcSweep => "dc",
            SpiceAnalysis::Batch(kind) => kind.names().0,
        }
    };
    let raw_lines: Vec<&str> = deck.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(raw_lines.len());
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    let mut skip_cont = false;
    let mut changed = false;

    for (idx, &raw_line) in raw_lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if skip_cont {
            if trimmed.starts_with('+') {
                continue;
            }
            if is_spice_continuation_spacer(trimmed) {
                out.push(raw_line.to_string());
                continue;
            }
            skip_cont = false;
        }
        if let Some(tok) = first_spice_token(raw_line) {
            match tok.as_str() {
                ".subckt" => {
                    subckt_depth += 1;
                    out.push(raw_line.to_string());
                    continue;
                }
                ".ends" => {
                    subckt_depth = subckt_depth.saturating_sub(1);
                    out.push(raw_line.to_string());
                    continue;
                }
                ".control" => {
                    control_depth += 1;
                    out.push(raw_line.to_string());
                    continue;
                }
                ".endc" => {
                    control_depth = control_depth.saturating_sub(1);
                    out.push(raw_line.to_string());
                    continue;
                }
                ".four"
                    if subckt_depth == 0
                        && control_depth == 0
                        && analysis != SpiceAnalysis::Transient =>
                {
                    skip_cont = true;
                    changed = true;
                    continue;
                }
                ".meas" | ".measure" if subckt_depth == 0 && control_depth == 0 => {
                    let mut logical = strip_spice_inline_comment(trimmed).trim().to_string();
                    for &next in &raw_lines[idx + 1..] {
                        let t = next.trim();
                        if let Some(rest) = t.strip_prefix('+') {
                            let clean = strip_spice_inline_comment(rest).trim();
                            if !clean.is_empty() {
                                logical.push(' ');
                                logical.push_str(clean);
                            }
                        } else if is_spice_continuation_spacer(t) {
                            continue;
                        } else {
                            break;
                        }
                    }
                    let meas_kind = logical
                        .split_whitespace()
                        .nth(1)
                        .map(|s| s.to_ascii_lowercase());
                    if let Some(ref k) = meas_kind
                        && matches!(k.as_str(), "tran" | "ac" | "dc" | "op" | "sp" | "noise")
                        && k != want_mode
                    {
                        skip_cont = true;
                        changed = true;
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(raw_line.to_string());
    }
    if !changed {
        return deck.to_string();
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

/// Strip top-level `.print <kind> ...` cards whose analysis kind does not match `want_kind`
/// (e.g. strip `.print ac`/`tran`/`dc`/`op` when substituting a `.sp` workbook directive, or
/// strip `.print sp` when substituting `.ac`), peeking past `+` continuation spacers when the
/// kind sits on a continuation line, and preserving `.subckt`/`.control` blocks
/// and intermediate comment lines verbatim.
fn strip_mismatched_prints(deck: &str, want_kind: &str) -> String {
    let lines: Vec<&str> = deck.lines().collect();
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    let mut skip_cont = false;
    let mut out: Vec<&str> = Vec::new();
    let mut changed = false;
    for (idx, &line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if skip_cont {
            if trimmed.starts_with('+') {
                continue;
            }
            if is_spice_continuation_spacer(trimmed) {
                out.push(line);
                continue;
            }
            skip_cont = false;
        }
        if let Some(tok) = first_spice_token(line) {
            match tok.as_str() {
                ".subckt" => subckt_depth += 1,
                ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
                ".control" => control_depth += 1,
                ".endc" => control_depth = control_depth.saturating_sub(1),
                ".print" if subckt_depth == 0 && control_depth == 0 => {
                    let cleaned = strip_spice_inline_comment(line);
                    let kind_opt = cleaned.split_whitespace().nth(1).map(str::to_string).or_else(|| {
                        for &next in &lines[idx + 1..] {
                            let nt = next.trim();
                            if is_spice_continuation_spacer(nt) {
                                continue;
                            }
                            if let Some(rest) = nt.strip_prefix('+') {
                                let nc = strip_spice_inline_comment(rest);
                                if let Some(k) = nc.split_whitespace().next() {
                                    return Some(k.to_string());
                                }
                                continue;
                            }
                            break;
                        }
                        None
                    });
                    if let Some(k) = kind_opt
                        && !k.eq_ignore_ascii_case(want_kind)
                    {
                        skip_cont = true;
                        changed = true;
                        continue;
                    }
                }
                _ => {}
            }
        }
        out.push(line);
    }
    if !changed {
        return deck.to_string();
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

/// Prepare a schematic SPICE deck for simulation, applying any active workbook directive
/// (including multi-line solver `.option` lines) and extra workbook SPICE directives (`.save ...`)
/// over the freshly prepared deck.
pub fn prepare_run_deck(
    raw_deck: &str,
    mode_override: Option<SpiceAnalysis>,
    fallback_analysis: SpiceAnalysis,
    workbook_directive: Option<&str>,
    extra_directives: &[String],
) -> (SpiceAnalysis, String) {
    let specified = workbook_directive.and_then(spice_analysis_from_command);
    if let Some(mode @ SpiceAnalysis::Batch(kind)) = specified.or(mode_override).or_else(|| detect_deck_analysis(raw_deck)) {
        let mut deck = match workbook_directive {
            Some(cmd) if specified.is_some() => replace_analysis_directive_in_deck(raw_deck, cmd),
            _ if detect_deck_analysis(raw_deck) == Some(mode) => raw_deck.to_owned(),
            _ => apply_analysis_to_deck(raw_deck, mode),
        };
        deck = strip_mismatched_prints(&deck, kind.names().0);
        deck = strip_mismatched_meas_and_four(&deck, mode);
        return (mode, inject_extra_spice_directives(&deck, extra_directives));
    }
    // When a workbook / command-editor directive overrides the schematic's analysis, substitute
    // it and drop mismatched `.print` lines FIRST so `prepare_schematic_deck` injects the right
    // `.save all` and `.print <final_kind>` defaults for the final analysis.
    let (analysis, mut deck) = if let Some(dir_cmd) = workbook_directive
        && is_spice_analysis_directive(dir_cmd)
    {
        let substituted = replace_analysis_directive_in_deck(raw_deck, dir_cmd);
        let target_mode = spice_analysis_from_command(dir_cmd).unwrap_or(fallback_analysis);
        let want_print = if deck_has_sparam_directive(dir_cmd) {
            "sp"
        } else {
            match target_mode {
                SpiceAnalysis::OperatingPoint => "op",
                SpiceAnalysis::Transient => "tran",
                SpiceAnalysis::AcSweep => "ac",
                SpiceAnalysis::DcSweep => "dc",
                SpiceAnalysis::Batch(kind) => kind.names().0,
            }
        };
        let cleaned = strip_mismatched_prints(&substituted, want_print);
        prepare_schematic_deck(&cleaned, None, target_mode)
    } else {
        prepare_schematic_deck(raw_deck, mode_override, fallback_analysis)
    };
    deck = strip_mismatched_meas_and_four(&deck, analysis);
    if !extra_directives.is_empty() {
        deck = inject_extra_spice_directives(&deck, extra_directives);
    }
    (analysis, deck)
}

/// Prepare a freshly exported schematic SPICE deck for simulation:
/// - If `mode_override` is `Some(mode)`, rewrites the analysis card and probes for `mode`.
/// - Otherwise, if the deck already declares a top-level `.op`/`.tran`/`.ac`/`.dc` card,
///   preserves that exact analysis card (and any existing `.print`), appending only a
///   missing `.print` directive before `.end` when none is present.
/// - Otherwise, applies `fallback_analysis`.
pub fn prepare_schematic_deck(
    raw_deck: &str,
    mode_override: Option<SpiceAnalysis>,
    fallback_analysis: SpiceAnalysis,
) -> (SpiceAnalysis, String) {
    let detected = detect_deck_analysis(raw_deck);
    if let Some(mode) = mode_override {
        if detected != Some(mode) || has_multiple_deck_analyses(raw_deck) {
            return (mode, apply_analysis_to_deck(raw_deck, mode));
        }
    } else if let Some(first) = detected
        && has_multiple_deck_analyses(raw_deck)
    {
        return (first, apply_analysis_to_deck(raw_deck, first));
    }
    if let Some(detected) = detected {
        let is_sp = detected == SpiceAnalysis::AcSweep && deck_has_sparam_directive(raw_deck);
        let want_print = if is_sp {
            "sp"
        } else {
            match detected {
                SpiceAnalysis::OperatingPoint => "op",
                SpiceAnalysis::Transient => "tran",
                SpiceAnalysis::AcSweep => "ac",
                SpiceAnalysis::DcSweep => "dc",
                SpiceAnalysis::Batch(kind) => kind.names().0,
            }
        };
        let cleaned_deck = strip_mismatched_prints(raw_deck, want_print);
        let raw_deck = cleaned_deck.as_str();
        let mut has_print = false;
        let mut has_print_sp = false;
        let mut has_save_all = false;
        for card in fold_top_level_spice_cards(raw_deck) {
            if let Some(tok) = first_spice_token(&card) {
                match tok.as_str() {
                    ".print" => {
                        has_print = true;
                        if card
                            .split_whitespace()
                            .nth(1)
                            .is_some_and(|k| k.eq_ignore_ascii_case("sp"))
                        {
                            has_print_sp = true;
                        }
                    }
                    ".save" => {
                        if card
                            .split_whitespace()
                            .skip(1)
                            .any(|t| t.eq_ignore_ascii_case("all"))
                        {
                            has_save_all = true;
                        }
                    }
                    _ => {}
                }
            }
        }
        let print_satisfied = if is_sp { has_print_sp } else { has_print };
        if print_satisfied && (!is_sp || has_save_all) {
            return (detected, raw_deck.to_string());
        }
        let mut subckt_depth = 0usize;
        let mut control_depth = 0usize;
        // Keep the schematic's original analysis card verbatim; only insert a missing `.save all`
        // (required by batch ngspice `.sp`) and/or `.print` line before the top-level `.end`.
        let mut injected_lines: Vec<String> = Vec::new();
        if is_sp && !has_save_all {
            injected_lines.push(".save all".to_string());
        }
        if !print_satisfied {
            if is_sp {
                let mut ports: Vec<u32> = parse_smith_port_impedances_opt(raw_deck).into_keys().collect();
                ports.sort_unstable();
                let mut sp_exprs: Vec<String> = Vec::new();
                if ports.len() >= 2 {
                    for &p in &ports {
                        sp_exprs.push(format!("s_{p}_{p}"));
                    }
                    for &r in &ports {
                        for &d in &ports {
                            if r != d && sp_exprs.len() < 8 {
                                sp_exprs.push(format!("s_{r}_{d}"));
                            }
                        }
                    }
                } else {
                    sp_exprs.extend(["s_1_1", "s_2_2", "s_2_1"].into_iter().map(str::to_string));
                }
                injected_lines.push(format!(".print sp {}", sp_exprs.join(" ")));
            } else {
                let (nodes, v_sources) = extract_spice_signals_and_sources(raw_deck);
                let print_nodes: Vec<&str> = match detected {
                    SpiceAnalysis::AcSweep => {
                        let driven = voltage_source_positive_nodes(raw_deck);
                        let non_driven: Vec<&str> = nodes
                            .iter()
                            .filter(|n| !driven.iter().any(|d| d == &n.to_ascii_lowercase()))
                            .take(6)
                            .map(String::as_str)
                            .collect();
                        if !non_driven.is_empty() {
                            non_driven
                        } else {
                            nodes.iter().take(6).map(String::as_str).collect()
                        }
                    }
                    _ => nodes.iter().take(6).map(String::as_str).collect(),
                };
                let mut print_exprs: Vec<String> =
                    print_nodes.iter().map(|n| format!("v({n})")).collect();
                if detected == SpiceAnalysis::OperatingPoint {
                    for src in v_sources.iter().take(6) {
                        print_exprs.push(format!("i({src})"));
                    }
                }
                if !print_exprs.is_empty() {
                    let mode_kw = match detected {
                        SpiceAnalysis::OperatingPoint => "op",
                        SpiceAnalysis::Transient => "tran",
                        SpiceAnalysis::AcSweep => "ac",
                        SpiceAnalysis::DcSweep => "dc",
                        SpiceAnalysis::Batch(kind) => kind.names().0,
                    };
                    injected_lines.push(format!(".print {mode_kw} {}", print_exprs.join(" ")));
                }
            }
        }
        if injected_lines.is_empty() {
            return (detected, raw_deck.to_string());
        }
        let mut out_lines: Vec<String> = Vec::new();
        let mut inserted = false;
        subckt_depth = 0;
        control_depth = 0;
        for line in raw_deck.lines() {
            if let Some(tok) = first_spice_token(line) {
                match tok.as_str() {
                    ".subckt" => subckt_depth += 1,
                    ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
                    ".control" => control_depth += 1,
                    ".endc" => control_depth = control_depth.saturating_sub(1),
                    ".end" if subckt_depth == 0 && control_depth == 0 && !inserted => {
                        out_lines.extend(injected_lines.iter().cloned());
                        inserted = true;
                    }
                    _ => {}
                }
            }
            out_lines.push(line.to_string());
        }
        if !inserted {
            out_lines.extend(injected_lines);
            out_lines.push(".end".to_string());
        }
        let mut out = out_lines.join("\n");
        out.push('\n');
        return (detected, out);
    }
    (fallback_analysis, apply_analysis_to_deck(raw_deck, fallback_analysis))
}

/// Discover `blood-kicad-cli` (or `kicad-cli`) for SPICE netlist export.
pub fn find_spice_cli(cli_override: Option<&Path>) -> Result<PathBuf, String> {
    if let Some(p) = cli_override {
        let p = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf());
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!("Configured KiCad CLI not found: {}", p.display()));
    }
    crate::editors::multiboard::require_blood_cli()
}

fn copy_schematic_support_tree(
    src_dir: &Path,
    dst_dir: &Path,
    exclude_canon: &Path,
) -> Result<(), String> {
    std::fs::create_dir_all(dst_dir)
        .map_err(|e| format!("Cannot create staging directory {}: {e}", dst_dir.display()))?;
    let entries = std::fs::read_dir(src_dir)
        .map_err(|e| format!("Cannot read schematic directory {}: {e}", src_dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if path == exclude_canon
            || std::fs::canonicalize(&path)
                .ok()
                .is_some_and(|c| c == exclude_canon || c.starts_with(exclude_canon))
        {
            continue;
        }
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_symlink() {
            continue;
        }
        let name = entry.file_name();
        if ft.is_dir() {
            let name_s = name.to_string_lossy();
            if name_s.starts_with('.')
                || matches!(name_s.as_ref(), "target" | "node_modules" | "build" | "__pycache__")
            {
                continue;
            }
            copy_schematic_support_tree(&path, &dst_dir.join(&name), exclude_canon)?;
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_default();
        if matches!(
            ext.as_str(),
            "kicad_sch" | "kicad_pro" | "kicad_sym" | "lib" | "cir" | "sp" | "mod" | "sub" | "txt"
        ) {
            let dst = dst_dir.join(&name);
            std::fs::copy(&path, &dst).map_err(|e| {
                format!(
                    "Cannot copy schematic support file {} to {}: {e}",
                    path.display(),
                    dst.display()
                )
            })?;
        }
    }
    Ok(())
}

/// Export a runnable SPICE netlist from a real schematic using `blood-kicad-cli sch export netlist
/// --format spice`. When any sheet in `unsaved_sheets` belongs to `root_sch`'s project directory,
/// stages a temporary recursive copy of the schematic tree with unsaved buffers overlaid so disk
/// files are never modified.
pub fn export_schematic_spice_deck(
    root_sch: &Path,
    unsaved_sheets: &[(PathBuf, String)],
    cli_override: Option<&Path>,
) -> Result<String, String> {
    let cli = find_spice_cli(cli_override)?;
    export_schematic_spice_deck_in(root_sch, unsaved_sheets, Command::new(cli), &spice_temp_base())
}

fn export_schematic_spice_deck_in(
    root_sch: &Path,
    unsaved_sheets: &[(PathBuf, String)],
    mut cmd: Command,
    temp_base: &Path,
) -> Result<String, String> {
    let tmp = tempfile::Builder::new()
        .prefix("kicad-spice-export-")
        .tempdir_in(temp_base)
        .map_err(|e| format!("Cannot create SPICE export temp dir: {e}"))?;
    let exclude_canon =
        std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());

    let root_dir = root_sch
        .parent()
        .ok_or_else(|| format!("Schematic path has no parent: {}", root_sch.display()))?;
    let canonical_root_dir =
        std::fs::canonicalize(root_dir).unwrap_or_else(|_| root_dir.to_path_buf());

    // Keep only unsaved sheets that belong to this schematic's project tree.
    let mut relevant: Vec<(PathBuf, &str)> = Vec::new();
    for (sheet_path, text) in unsaved_sheets {
        let rel = sheet_path
            .strip_prefix(root_dir)
            .ok()
            .map(PathBuf::from)
            .or_else(|| {
                std::fs::canonicalize(sheet_path)
                    .ok()
                    .and_then(|c| c.strip_prefix(&canonical_root_dir).ok().map(PathBuf::from))
            });
        if let Some(rel) = rel {
            relevant.push((rel, text.as_str()));
        }
    }

    let (input_sch, staged_root) = if relevant.is_empty() {
        (root_sch.to_path_buf(), None)
    } else {
        let root_name = root_sch
            .file_name()
            .ok_or_else(|| format!("Invalid schematic filename: {}", root_sch.display()))?;
        let work_dir = tmp.path().join("work");
        // Pass 1: copy the project schematic tree recursively so saved sub-sheets (e.g.
        // `sub/filter.kicad_sch`) are preserved even when only the root or a sibling is dirty,
        // while excluding our own staging tempdir so a schematic inside `temp_base` never
        // self-copies.
        copy_schematic_support_tree(root_dir, &work_dir, &exclude_canon)?;
        // Pass 2: overlay all relevant unsaved sheet buffers onto the staged tree.
        for (rel, text) in &relevant {
            let target = work_dir.join(rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Cannot create staged subdir {}: {e}", parent.display()))?;
            }
            std::fs::write(&target, text)
                .map_err(|e| format!("Cannot stage unsaved sheet {}: {e}", target.display()))?;
        }
        (
            work_dir.join(root_name),
            Some((work_dir, root_dir.to_path_buf())),
        )
    };

    let out_cir = tmp.path().join("schematic.cir");

    no_console(&mut cmd);
    cmd.args(["sch", "export", "netlist", "--format", "spice", "-o"])
        .arg(&out_cir)
        .arg(&input_sch)
        .env("BLOOD_KICAD_NO_BRIDGE", "1");
    if let Some(root_dir) = root_sch.parent() {
        cmd.env("KIPRJMOD", root_dir);
    }

    let out = cmd
        .output()
        .map_err(|e| format!("Failed to run {}: {e}", Path::new(cmd.get_program()).display()))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(format!("SPICE netlist export failed ({}): {detail}", out.status));
    }
    let mut deck = std::fs::read_to_string(&out_cir)
        .map_err(|e| format!("Cannot read exported SPICE netlist {}: {e}", out_cir.display()))?;
    if deck.trim().is_empty() {
        return Err("Exported SPICE netlist is empty.".into());
    }
    // Rewrite any `.include`/`.lib` paths that resolved into the temporary staging folder
    // back to the real project directory so model files remain valid after `tmp` is dropped.
    if let Some((work_dir, real_dir)) = staged_root {
        let real_str = real_dir.to_string_lossy();
        let mut prefixes = vec![work_dir.to_string_lossy().into_owned()];
        if let Ok(canon) = std::fs::canonicalize(&work_dir) {
            let cs = canon.to_string_lossy().into_owned();
            if !prefixes.contains(&cs) {
                prefixes.push(cs);
            }
        }
        deck = deck
            .lines()
            .map(|line| {
                let is_inc = matches!(
                    first_spice_token(line).as_deref(),
                    Some(".include" | ".inc" | ".lib")
                );
                if is_inc {
                    let mut rewritten = line.to_string();
                    for pref in &prefixes {
                        if rewritten.contains(pref.as_str()) {
                            rewritten = rewritten.replace(pref.as_str(), real_str.as_ref());
                        }
                    }
                    rewritten
                } else {
                    line.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        deck.push('\n');
    }
    Ok(deck)
}

impl SpiceSimState {
    /// Request one background check on first use. Reopening during it shares the result.
    pub(super) fn open(&mut self) -> bool {
        self.is_open = true;
        if self.probe != SpiceProbe::Idle {
            return false;
        }
        self.probe = SpiceProbe::Checking;
        true
    }

    pub(super) fn check_ngspice() -> bool {
        let Ok(tmp) = tempfile::tempdir_in(spice_temp_base()) else { return false };
        ngspice_command(tmp.path())
            .is_ok_and(|mut cmd| cmd.args(["-n", "--version"]).output().is_ok_and(|out| out.status.success()))
    }

    pub(super) fn checked(&mut self, ready: bool) {
        self.probe = if ready { SpiceProbe::Ready } else { SpiceProbe::Unavailable };
    }

    /// Load a freshly exported SPICE netlist for `root`, preserving explicit simulation
    /// directives already present in the schematic or applying the selected analysis mode.
    pub fn load_schematic_deck(&mut self, root: PathBuf, raw_deck: String) {
        self.source_schematic = Some(root);
        self.result = None;
        self.result_analysis = None;
        self.result_deck = None;
        self.last_log.clear();
        self.warning = None;
        self.error = None;
        self.raw_deck = raw_deck;
        let (mode, deck) = prepare_run_deck(
            &self.raw_deck,
            self.analysis_overridden.then_some(self.analysis),
            self.analysis,
            self.workbook_directive.as_deref(),
            &self.workbook_extra_directives,
        );
        self.analysis = mode;
        self.deck = deck;
        self.canonicalize_probes_against_deck();
    }

    /// Resolve any pre-Run picked single current probes (e.g. `I(LED1)` -> `I(DLED1)`) against
    /// `self.deck`, deduplicating after remapping and surfacing a warning for any probe that
    /// resolves to a subcircuit or missing device. Scoped to `pending_current_probes` so loaded workbook currents such as
    /// `I(Q1:c)` are preserved intact.
    pub fn canonicalize_probes_against_deck(&mut self) {
        if self.deck.trim().is_empty() {
            return;
        }
        let mut warnings: Vec<String> = Vec::new();
        {
            let mut st = self.ui.borrow_mut();
            let pending = std::mem::take(&mut st.pending_current_probes);
            if pending.is_empty() {
                return;
            }
            let mut next: Vec<String> = Vec::with_capacity(st.custom_probes.len());
            for probe in std::mem::take(&mut st.custom_probes) {
                let is_pending = pending.iter().any(|p| p.eq_ignore_ascii_case(&probe));
                let resolved = if is_pending
                    && !is_registered_user_signal(&probe, &self.user_defined_signals)
                {
                    let compact: String = probe.split_whitespace().collect();
                    if is_single_wrapped_call(&compact, "i(") {
                        let inner = &compact[2..compact.len() - 1];
                        match resolve_current_probe_in_deck(&self.deck, inner) {
                            Ok(r) => r,
                            Err(msg) => {
                                warnings.push(msg);
                                continue;
                            }
                        }
                    } else {
                        probe
                    }
                } else {
                    probe
                };
                if !next
                    .iter()
                    .any(|e| probe_matches_signal(e, &resolved, &self.user_defined_signals))
                {
                    next.push(resolved);
                }
            }
            st.custom_probes = next;
        }
        self.probe_warning = if warnings.is_empty() {
            None
        } else {
            Some(warnings.join(" | "))
        };
        if self.probe_warning.is_some() {
            self.warning = self.probe_warning.clone();
        }
    }

    fn merge_run_warning(&mut self, run_warning: Option<String>) -> Option<String> {
        match (self.probe_warning.take(), run_warning) {
            (Some(pw), Some(rw)) if !rw.contains(pw.as_str()) => Some(format!("{pw} | {rw}")),
            (Some(pw), _) => Some(pw),
            (None, rw) => rw,
        }
    }

    pub fn set_run_result(&mut self, res: Result<SpiceRunResult, String>) {
        self.running = false;
        match res {
            Ok(mut ok) => {
                self.canonicalize_probes_against_deck();
                {
                    let st = self.ui.borrow();
                    if st.smith_mode {
                        for wf in &mut ok.waveforms {
                            if !is_smith_reflection_trace(&wf.name)
                                || st
                                    .smith_stashed_traces
                                    .iter()
                                    .any(|s| s.vector.eq_ignore_ascii_case(&wf.name))
                            {
                                wf.visible = false;
                            }
                        }
                    }
                }
                self.last_log = ok.raw_log.clone();
                self.warning = self.merge_run_warning(empty_run_warning(&self.deck, &ok, ""));
                self.result = Some(ok);
                self.result_analysis = Some(self.analysis);
                self.result_deck = Some(self.effective_deck());
                self.error = None;
            }
            Err(err) => {
                self.canonicalize_probes_against_deck();
                let err = match self.probe_warning.take() {
                    Some(pw) if !err.contains(pw.as_str()) => format!("{pw} ({err})"),
                    _ => err,
                };
                self.result = None;
                self.result_analysis = None;
                self.result_deck = None;
                self.warning = None;
                self.error = Some(err);
            }
        }
    }

    pub fn set_run_outcome(&mut self, outcome: SpiceRunOutcome) {
        self.running = false;
        self.last_log = outcome.combined_log;
        match outcome.result {
            Ok(mut ok) => {
                self.canonicalize_probes_against_deck();
                {
                    let st = self.ui.borrow();
                    if st.smith_mode {
                        for wf in &mut ok.waveforms {
                            if !is_smith_reflection_trace(&wf.name)
                                || st
                                    .smith_stashed_traces
                                    .iter()
                                    .any(|s| s.vector.eq_ignore_ascii_case(&wf.name))
                            {
                                wf.visible = false;
                            }
                        }
                    }
                }
                self.result = Some(ok);
                self.result_analysis = Some(self.analysis);
                self.result_deck = Some(self.effective_deck());
                self.warning = self.merge_run_warning(outcome.warning);
                self.error = None;
            }
            Err(err) => {
                self.canonicalize_probes_against_deck();
                let err = match self.probe_warning.take() {
                    Some(pw) if !err.contains(pw.as_str()) => format!("{pw} ({err})"),
                    _ => err,
                };
                self.result = None;
                self.result_analysis = None;
                self.result_deck = None;
                self.warning = None;
                self.error = Some(err);
            }
        }
    }

    pub fn outdated_result_notice(&self) -> Option<String> {
        if self.running {
            return None;
        }
        let ra = self.result.as_ref().and(self.result_analysis)?;
        if ra != self.analysis {
            return Some(format!(
                "Showing previous {} result — press Run to simulate {}",
                ra.label(),
                self.analysis.label()
            ));
        }
        if let Some(ref rd) = self.result_deck {
            let cur = self.effective_deck();
            if !cur.trim().is_empty() && cur != *rd {
                return Some(format!(
                    "Analysis changed since last {} run — press Run to update",
                    self.analysis.label()
                ));
            }
        }
        None
    }

    /// Return the probe list to pass to ngspice on Run: `custom_probes`, plus any stashed
    /// transmission traces (`S_i_j`, `i != j`) while in Smith mode so toggling Smith off shows
    /// them immediately without requiring a second Run.
    pub fn run_probes(&self) -> Vec<String> {
        let mut probes = self.custom_probes();
        let st = self.ui.borrow();
        if st.smith_mode && !probes.is_empty() {
            for s in &st.smith_stashed_traces {
                if !probes.iter().any(|p| p.eq_ignore_ascii_case(&s.vector)) {
                    probes.push(s.vector.clone());
                }
            }
        }
        probes
    }

    /// Return the live SPICE deck reflecting current tuner overrides, custom probes, and
    /// user-defined signal expressions (while keeping `self.deck` nominal for tuner extraction).
    pub fn effective_deck(&self) -> String {
        if self.deck.trim().is_empty() {
            return String::new();
        }
        let overrides = self.tuner_overrides();
        let probes = self.run_probes();
        let pending = self.pending_current_probes();
        apply_tuner_and_probes_with_pending(
            &self.deck,
            self.analysis,
            &overrides,
            &probes,
            &self.user_defined_signals,
            &pending,
        )
    }

    pub fn pending_current_probes(&self) -> Vec<String> {
        self.ui.borrow().pending_current_probes.clone()
    }

    pub fn set_load_error(&mut self, root: Option<PathBuf>, err: String) {
        self.source_schematic = root;
        self.raw_deck.clear();
        self.deck.clear();
        self.result = None;
        self.result_analysis = None;
        self.result_deck = None;
        self.last_log.clear();
        self.running = false;
        self.warning = None;
        self.probe_warning = None;
        self.error = Some(err);
    }

    pub fn set_analysis(&mut self, analysis: SpiceAnalysis) {
        self.analysis_overridden = true;
        if analysis == self.analysis
            && native_plot_analysis(&self.deck).is_none()
        {
            return;
        }
        self.analysis = analysis;
        if let Some((orig_mode, orig_cmd)) = self.opened_workbook_directive.clone()
            && orig_mode == analysis
        {
            self.workbook_directive = Some(orig_cmd);
        } else {
            self.workbook_directive = None;
        }
        let base = if !self.raw_deck.trim().is_empty() {
            self.raw_deck.clone()
        } else {
            self.deck.clone()
        };
        if !base.trim().is_empty() {
            let (_, rebuilt) = prepare_run_deck(
                &base,
                Some(analysis),
                analysis,
                self.workbook_directive.as_deref(),
                &self.workbook_extra_directives,
            );
            self.deck = rebuilt;
        }
    }

    pub fn tuner_overrides(&self) -> Vec<(String, f64)> {
        self.ui.borrow().tuner_overrides.clone()
    }

    pub fn custom_probes(&self) -> Vec<String> {
        self.ui.borrow().custom_probes.clone()
    }

    pub fn toggle_legend(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        st.show_legend = !st.show_legend;
        st.show_legend
    }

    pub fn toggle_cursors(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        st.cursors_enabled = !st.cursors_enabled;
        st.cursors_enabled
    }

    pub fn toggle_dotted_secondary(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        st.dotted_secondary = !st.dotted_secondary;
        st.dotted_secondary
    }

    pub fn toggle_dark_mode_plots(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        st.dark_mode_plots = !st.dark_mode_plots;
        st.dark_mode_plots
    }

    pub fn toggle_probes(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        let next = !(st.show_side_panel && st.show_probes);
        st.show_probes = next;
        if next {
            st.show_side_panel = true;
        }
        next
    }

    pub fn set_probes(&self, on: bool) {
        let mut st = self.ui.borrow_mut();
        st.show_probes = on;
        if on {
            st.show_side_panel = true;
        }
    }

    pub fn toggle_tuner(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        let next = !(st.show_side_panel && st.show_tuner);
        st.show_tuner = next;
        if next {
            st.show_side_panel = true;
        }
        next
    }

    pub fn set_tuner(&self, on: bool) {
        let mut st = self.ui.borrow_mut();
        st.show_tuner = on;
        if on {
            st.show_side_panel = true;
        }
    }

    /// Add a voltage or current probe signal (e.g. `V(/out)` or `I(R1)`) picked from the
    /// schematic (`eeschema.Simulation.probe`). Opens the Probes panel and deduplicates
    /// case-insensitively. Returns `Ok(true)` if added, `Ok(false)` if already probed.
    pub fn add_probe_signal(&mut self, signal: &str) -> Result<bool, String> {
        let sig = signal.trim();
        if sig.is_empty() {
            return Err("Probe signal cannot be empty.".into());
        }
        self.set_probes(true);
        let mut st = self.ui.borrow_mut();
        if st.custom_probes.is_empty()
            && let Some(res) = self.result.as_ref()
        {
            for wf in &res.waveforms {
                if wf.visible && !st.custom_probes.iter().any(|p| p.eq_ignore_ascii_case(&wf.name))
                {
                    st.custom_probes.push(wf.name.clone());
                }
            }
        }
        if st
            .custom_probes
            .iter()
            .any(|existing| probe_matches_signal(existing, sig, &self.user_defined_signals))
        {
            return Ok(false);
        }
        st.custom_probes.push(sig.to_string());
        if self.deck.trim().is_empty() {
            let compact: String = sig.split_whitespace().collect();
            if is_single_wrapped_call(&compact, "i(")
                && !st
                    .pending_current_probes
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(sig))
            {
                st.pending_current_probes.push(sig.to_string());
            }
        }
        Ok(true)
    }

    pub fn selected_tuners(&self) -> Vec<String> {
        self.ui.borrow().selected_tuners.clone()
    }

    /// Add a schematic symbol to the live component tuner (`eeschema.Simulation.tune`).
    /// Records the ref in `selected_tuners` without writing to `tuner_overrides` so clicking
    /// a component never alters its nominal value before an explicit adjustment (both before
    /// the first Run and across subsequent schematic nominal edits).
    /// Returns `Ok(true)` if added, `Ok(false)` if already selected in the tuner.
    pub fn add_tuner_for_symbol(&mut self, refdes: &str, _raw_value: &str) -> Result<bool, String> {
        let r = refdes.trim();
        if r.is_empty() || r.ends_with('?') || r.starts_with('#') {
            return Err(format!("Cannot tune '{r}': symbol is not an annotated component."));
        }
        let prefix = r.chars().next().unwrap_or_default().to_ascii_lowercase();
        if !matches!(prefix, 'r' | 'c' | 'l') {
            return Err(format!(
                "Cannot tune {r}: only passive R, C, and L components with numeric values can be tuned."
            ));
        }
        if !self.deck.is_empty()
            && !extract_tunable_components(&self.deck)
                .iter()
                .any(|c| c.refdes.eq_ignore_ascii_case(r))
        {
            return Err(format!(
                "Cannot tune {r}: not a tunable passive R, C, or L in the exported SPICE netlist (run the simulation again if this part was just added)."
            ));
        }
        self.set_tuner(true);
        let mut st = self.ui.borrow_mut();
        if st
            .selected_tuners
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(r))
        {
            return Ok(false);
        }
        st.selected_tuners.push(r.to_string());
        Ok(true)
    }

    pub fn zoom_in_x(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        let (nx0, nx1) = zoom_x_window(st.view_x0, st.view_x1, 0.5, 0.5);
        st.apply_zoom_x(nx0, nx1)
    }

    pub fn zoom_out_x(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        let (nx0, nx1) = zoom_x_window(st.view_x0, st.view_x1, 0.5, 2.0);
        st.apply_zoom_x(nx0, nx1)
    }

    pub fn zoom_in_y(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        let (ny0, ny1) = zoom_x_window(st.view_y0, st.view_y1, 0.5, 0.75);
        st.apply_zoom_y(ny0, ny1)
    }

    pub fn zoom_out_y(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        let (ny0, ny1) = zoom_x_window(st.view_y0, st.view_y1, 0.5, 1.0 / 0.75);
        st.apply_zoom_y(ny0, ny1)
    }

    pub fn zoom_fit(&self) -> bool {
        self.ui.borrow_mut().apply_fit()
    }

    pub fn toggle_track_cursor(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        st.track_cursor = !st.track_cursor;
        if !st.track_cursor {
            st.hover_x_frac = None;
        }
        st.track_cursor
    }

    /// True when the active simulation deck or latest results represent an S-parameter (`.sp`) run.
    pub fn is_sparam_run(&self) -> bool {
        self.result
            .as_ref()
            .is_some_and(|r| is_sparam_waveforms(&r.waveforms))
            || self
                .result_deck
                .as_deref()
                .is_some_and(deck_has_sparam_directive)
            || deck_has_sparam_directive(&self.deck)
    }

    pub fn is_smith_mode(&self) -> bool {
        self.ui.borrow().smith_mode
    }

    pub fn smith_view_params(&self) -> (f64, f64, f64) {
        let st = self.ui.borrow();
        (st.smith_zoom, st.smith_pan.0, st.smith_pan.1)
    }

    pub fn set_smith_view(&self, zoom: f64, pan_x: f64, pan_y: f64) {
        let mut st = self.ui.borrow_mut();
        st.smith_zoom = if zoom.is_finite() {
            zoom.clamp(1.0, 50.0)
        } else {
            1.0
        };
        if st.smith_zoom <= 1.0 + 1e-6 {
            st.smith_pan = (0.0, 0.0);
        } else {
            st.smith_pan = (
                if pan_x.is_finite() { pan_x.clamp(-10.0, 10.0) } else { 0.0 },
                if pan_y.is_finite() { pan_y.clamp(-10.0, 10.0) } else { 0.0 },
            );
        }
    }

    /// Toggle Smith chart view for S-parameter (`.sp`) results (`eeschema.Simulator.toggleSmithChart`,
    /// KiCad 17.4 `simulator_frame_ui.cpp:4911-5025`). Entering Smith mode stashes visible
    /// transmission traces (`S_i_j`, `i != j`) and hides them; leaving Smith mode restores them
    /// (including before Run after loading a workbook saved in Smith mode).
    pub fn toggle_smith_chart(&mut self) -> Result<bool, String> {
        let currently_on = self.ui.borrow().smith_mode;
        if !currently_on && !self.is_sparam_run() {
            return Err("Smith chart is only available for S-parameter (.sp) simulations.".into());
        }
        let mut st = self.ui.borrow_mut();
        let next = st.toggle_smith_mode(self.result.as_mut().map(|r| r.waveforms.as_mut_slice()));
        Ok(next)
    }

    pub fn undo_zoom(&self) -> bool {
        self.ui.borrow_mut().undo_zoom()
    }

    pub fn redo_zoom(&self) -> bool {
        self.ui.borrow_mut().redo_zoom()
    }

    /// Split the active analysis directive into `(command_line, options_line, extra_lines)`,
    /// picking the first actual analysis card (even if `.option` / `.save` precedes it),
    /// folding `+` continuations on both the analysis card and `.option`/`.options` cards after
    /// stripping inline comments, and preserving any extra lines (e.g. `.ic`, `.save`, `.nodeset`).
    fn split_analysis_command_parts(&self) -> (String, String, Vec<String>) {
        let raw = self
            .workbook_directive
            .clone()
            .unwrap_or_else(|| extract_active_analysis_command(&self.deck, self.analysis));
        let mut cmd_parts: Vec<String> = Vec::new();
        let mut opt_tokens: Vec<String> = Vec::new();
        let mut extra_lines: Vec<String> = Vec::new();
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Section {
            None,
            Cmd,
            Opt,
            Extra,
        }
        let mut section = Section::None;
        let mut found_cmd = false;
        for line in raw.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if is_spice_continuation_spacer(trimmed) {
                continue;
            }
            let code = strip_spice_inline_comment(trimmed).trim();
            if code.is_empty() {
                continue;
            }
            if let Some(rest) = code.strip_prefix('+') {
                let r = rest.trim();
                match section {
                    Section::Cmd => {
                        if !r.is_empty() {
                            cmd_parts.push(r.to_string());
                        }
                        continue;
                    }
                    Section::Opt => {
                        if !r.is_empty() {
                            opt_tokens.push(r.to_string());
                        }
                        continue;
                    }
                    Section::Extra => {
                        extra_lines.push(line.to_string());
                        continue;
                    }
                    Section::None => {}
                }
            }
            if !found_cmd && spice_analysis_from_line(code).is_some() {
                found_cmd = true;
                section = Section::Cmd;
                cmd_parts.push(code.to_string());
                continue;
            }
            let first = code.split_whitespace().next().unwrap_or("");
            if first.eq_ignore_ascii_case(".option") || first.eq_ignore_ascii_case(".options") {
                section = Section::Opt;
                let body = code[first.len()..].trim();
                if !body.is_empty() {
                    opt_tokens.push(body.to_string());
                }
            } else {
                section = Section::Extra;
                extra_lines.push(line.to_string());
            }
        }
        let cmd = if cmd_parts.is_empty() {
            extract_active_analysis_command(&self.deck, self.analysis)
        } else {
            cmd_parts.join(" ")
        };
        let opts = if opt_tokens.is_empty() {
            String::new()
        } else {
            format!(".option {}", opt_tokens.join(" "))
        };
        (cmd, opts, extra_lines)
    }

    /// Return `(command_line, options_line)` to pre-populate the Edit Simulation Command dialog
    /// (`eeschema.Simulation.simAnalysisProperties`).
    pub fn current_analysis_command_parts(&self) -> (String, String) {
        let (cmd, opts, _) = self.split_analysis_command_parts();
        (cmd, opts)
    }

    /// Validate and apply a user-edited SPICE analysis command (+ optional `.option` line) from
    /// `eeschema.Simulation.simAnalysisProperties`, updating `analysis`, `workbook_directive`,
    /// `opened_workbook_directive`, and rebuilding `self.deck` preview immediately via
    /// `prepare_run_deck`. Returns `Ok((changed, summary))`; a no-op Apply (`changed == false`)
    /// is checked BEFORE parsing so untouched directives (expressions, extra cards, formatting)
    /// never error and leave `workbook_directive`, `deck`, and any running simulation untouched.
    pub fn apply_custom_analysis_command(
        &mut self,
        cmd_text: &str,
        options_text: &str,
    ) -> Result<(bool, String), String> {
        let (cur_cmd, cur_opts, extra_lines) = self.split_analysis_command_parts();
        if cmd_text.trim() == cur_cmd.trim() && options_text.trim() == cur_opts.trim() {
            return Ok((false, format!("{} (unchanged)", self.analysis.label())));
        }
        let (mode, mut full_cmd) = parse_sim_analysis_command(cmd_text, options_text)?;
        if !extra_lines.is_empty() {
            full_cmd.push('\n');
            full_cmd.push_str(&extra_lines.join("\n"));
        }
        self.analysis = mode;
        self.analysis_overridden = true;
        self.workbook_directive = Some(full_cmd.clone());
        self.opened_workbook_directive = Some((mode, full_cmd.clone()));
        let base = if !self.raw_deck.trim().is_empty() {
            self.raw_deck.clone()
        } else {
            self.deck.clone()
        };
        if !base.trim().is_empty() {
            let (_, rebuilt) = prepare_run_deck(
                &base,
                Some(mode),
                mode,
                self.workbook_directive.as_deref(),
                &self.workbook_extra_directives,
            );
            self.deck = rebuilt;
        }
        Ok((true, format!("{} — {}", mode.label(), full_cmd.replace('\n', " ; "))))
    }

    /// Return the current user-defined signal expressions joined with `"; "` for editing in
    /// `eeschema.Simulation.editUserDefinedSignals`.
    pub fn user_defined_signals_text(&self) -> String {
        self.user_defined_signals.join("; ")
    }

    /// Validate and apply a `;`-separated list of user-defined signal expressions.
    /// Returns `Ok((changed, summary))`; an untouched Apply (`changed == false`) does not disturb
    /// any in-flight run. Removed user-defined signals are also pruned from `custom_probes`.
    pub fn apply_user_defined_signals(&mut self, raw: &str) -> Result<(bool, String), String> {
        let cur_text = self.user_defined_signals_text();
        if raw.trim() == cur_text.trim() {
            return Ok((false, format!("{} signal(s) (unchanged)", self.user_defined_signals.len())));
        }
        let next = parse_user_defined_signals(raw)?;
        if next == self.user_defined_signals {
            return Ok((false, format!("{} signal(s) (unchanged)", self.user_defined_signals.len())));
        }
        let removed: Vec<String> = self
            .user_defined_signals
            .iter()
            .filter(|old| !is_registered_user_signal(old, &next))
            .cloned()
            .collect();
        self.user_defined_signals = next;
        if !removed.is_empty() {
            let mut st = self.ui.borrow_mut();
            st.custom_probes
                .retain(|p| !is_registered_user_signal(p, &removed));
        }
        Ok((
            true,
            format!("{} user-defined signal(s)", self.user_defined_signals.len()),
        ))
    }

    /// Default `.wbk` workbook path for Save Workbook (`workbook_path` if set, otherwise
    /// `<schematic_stem>.wbk` beside `source_schematic`, matching `simulator_frame.cpp:945-956`).
    pub fn default_workbook_path(&self) -> Option<PathBuf> {
        self.workbook_path
            .clone()
            .or_else(|| self.source_schematic.as_ref().map(|p| p.with_extension("wbk")))
    }

    /// Serialize the current simulator configuration to KiCad `.wbk` JSON
    /// (`simulator_frame_ui.cpp:4583-4770`). When a workbook was opened, patches only supported
    /// fields on `tabs[0]` so extra tabs, measurements, cursors, dual AC gain/phase entries,
    /// `.kicad` options, and `user_defined_signals` are preserved losslessly.
    pub fn save_workbook_json(&self) -> String {
        let deck = self.effective_deck();
        let active_cmd = self
            .workbook_directive
            .clone()
            .unwrap_or_else(|| extract_active_analysis_command(&deck, self.analysis));
        let active_is_sp = deck_has_sparam_directive(&active_cmd);
        let analysis_name = match self.analysis {
            SpiceAnalysis::Transient => "TRAN",
            SpiceAnalysis::AcSweep if active_is_sp => "SP",
            SpiceAnalysis::AcSweep => "AC",
            SpiceAnalysis::DcSweep => "DC",
            SpiceAnalysis::Batch(kind) => kind.names().1,
            SpiceAnalysis::OperatingPoint => "OP",
        };
        let st = self.ui.borrow();
        let save_smith_mode = st.smith_mode && active_is_sp;
        let desired_signals: Vec<(String, u32)> = {
            let mut out: Vec<(String, u32)> = Vec::new();
            if let Some(res) = self.result.as_ref() {
                for wf in res.waveforms.iter().filter(|w| w.visible) {
                    let base_name = waveform_base_signal_name(&wf.name);
                    // Preserve the user's original spacing (e.g. `v(in) - v(out)`) when a custom
                    // probe or user-defined signal matches the compacted waveform name.
                    let matched_probe = st
                        .custom_probes
                        .iter()
                        .chain(self.user_defined_signals.iter())
                        .find(|p| probe_matches_signal(p, base_name, &self.user_defined_signals));
                    // Never write an unmatched truncated/ambiguous fallback header into a workbook
                    // when explicit `custom_probes` are active (those are preserved directly below)
                    // or when the header has unbalanced parentheses.
                    if matched_probe.is_none()
                        && (!st.custom_probes.is_empty() || has_unbalanced_parens(base_name))
                    {
                        continue;
                    }
                    let is_sp = self.is_sparam_run();
                    if st.smith_mode
                        && (!is_smith_reflection_trace(base_name)
                            || st
                                .smith_stashed_traces
                                .iter()
                                .any(|s| s.vector.eq_ignore_ascii_case(base_name)))
                    {
                        continue;
                    }
                    let display_name = matched_probe
                        .map(|p| {
                            let t = p.trim();
                            if !t.contains('(')
                                && !t.starts_with('@')
                                && !(is_sp && parse_sparam_ports(t).is_some())
                                && !is_registered_user_signal(t, &self.user_defined_signals)
                            {
                                format!("V({t})")
                            } else {
                                t.to_string()
                            }
                        })
                        .unwrap_or_else(|| base_name.to_string());
                    if !out
                        .iter()
                        .any(|(d, _)| probe_matches_signal(d, &display_name, &self.user_defined_signals))
                    {
                        out.push((display_name, wf.color));
                    }
                }
                // Preserve any workbook/custom probes that ngspice did not plot (e.g. KiCad-only
                // `P(R15)` or `abs(v1:power)`) unless the user explicitly removed them or hid a
                // matching plotted waveform.
                let is_sp = self.is_sparam_run();
                for (i, probe) in st.custom_probes.iter().enumerate() {
                    if st.smith_mode && !is_smith_reflection_trace(probe) {
                        continue;
                    }
                    let is_user_expr = is_registered_user_signal(probe, &self.user_defined_signals);
                    let sig = if probe.contains('(')
                        || probe.starts_with('@')
                        || is_user_expr
                        || (is_sp && parse_sparam_ports(probe.trim()).is_some())
                    {
                        probe.trim().to_string()
                    } else {
                        format!("V({})", probe.trim())
                    };
                    let in_result = res.waveforms.iter().any(|w| {
                        let base = waveform_base_signal_name(&w.name);
                        probe_matches_signal(probe, base, &self.user_defined_signals)
                            || probe_matches_signal(&sig, base, &self.user_defined_signals)
                    });
                    if !in_result
                        && !out
                            .iter()
                            .any(|(d, _)| probe_matches_signal(d, &sig, &self.user_defined_signals))
                    {
                        out.push((sig, TRACE_PALETTE[i % TRACE_PALETTE.len()]));
                    }
                }
            } else {
                let is_sp = self.is_sparam_run();
                for (i, probe) in st.custom_probes.iter().enumerate() {
                    if st.smith_mode && !is_smith_reflection_trace(probe) {
                        continue;
                    }
                    let is_user_expr = is_registered_user_signal(probe, &self.user_defined_signals);
                    let sig = if probe.contains('(')
                        || probe.starts_with('@')
                        || is_user_expr
                        || (is_sp && parse_sparam_ports(probe.trim()).is_some())
                    {
                        probe.trim().to_string()
                    } else {
                        format!("V({})", probe.trim())
                    };
                    out.push((sig, TRACE_PALETTE[i % TRACE_PALETTE.len()]));
                }
            }
            out
        };

        let make_fresh_traces =
            |sig: &str, col: u32, y_base_override: Option<u32>| -> Vec<serde_json::Value> {
                let r = (col >> 16) & 0xff;
                let g = (col >> 8) & 0xff;
                let b = col & 0xff;
                let color = format!("rgb({r}, {g}, {b})");
                let y_base: u32 = y_base_override.unwrap_or_else(|| {
                    let s = sig.trim();
                    if looks_like_power_signal(s, &self.user_defined_signals)
                        || s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("p("))
                    {
                        0x0010
                    } else if s.get(..2).is_some_and(|p| p.eq_ignore_ascii_case("i("))
                        || is_current_trace(s)
                    {
                        0x0002
                    } else {
                        0x0001
                    }
                });
                match self.analysis {
                    SpiceAnalysis::Transient => vec![serde_json::json!({
                        "trace_type": y_base | 0x0100,
                        "signal": sig,
                        "color": color,
                    })],
                    SpiceAnalysis::AcSweep => {
                        let x_freq: u32 = if active_cmd.to_ascii_lowercase().contains(" lin ") {
                            0x0200
                        } else {
                            0x0400
                        };
                        let mut v = vec![serde_json::json!({
                            "trace_type": y_base | 0x0008 | x_freq,
                            "signal": sig,
                            "color": color,
                        })];
                        if st.show_phase {
                            v.push(serde_json::json!({
                                "trace_type": y_base | 0x0004 | x_freq,
                                "signal": sig,
                                "color": color,
                            }));
                        }
                        v
                    }
                    SpiceAnalysis::DcSweep => vec![serde_json::json!({
                        "trace_type": y_base | 0x0800,
                        "signal": sig,
                        "color": color,
                    })],
                    SpiceAnalysis::OperatingPoint | SpiceAnalysis::Batch(_) => vec![serde_json::json!({
                        "trace_type": if y_base == 0 { 0x0001 } else { y_base },
                        "signal": sig,
                        "color": color,
                    })],
                }
            };

        let root = if let Some((_, orig_root)) = self.workbook_snapshot.as_ref() {
            let mut patched = orig_root.clone();
            if let Some(tab) = patched
                .get_mut("tabs")
                .and_then(|v| v.as_array_mut())
                .and_then(|arr| arr.first_mut())
                .and_then(|v| v.as_object_mut())
            {
                let orig_cmds: Vec<String> = tab
                    .get("commands")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|v| v.as_str().filter(|s| !s.trim().is_empty()))
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                let orig_analysis = parse_workbook_analysis(
                    &orig_cmds,
                    tab.get("analysis").and_then(|v| v.as_str()),
                );
                let analysis_changed = orig_analysis != Some(self.analysis);

                tab.insert("analysis".into(), serde_json::json!(analysis_name));
                // Patch only the active simulation directive in `commands`, preserving KiCad
                // options like `.kicad adjustpaths`, `.save all`, `.probe alli`.
                let cmds_arr = tab
                    .entry("commands".to_string())
                    .or_insert_with(|| serde_json::json!([]));
                if let Some(arr) = cmds_arr.as_array_mut() {
                    if let Some(slot) = arr.iter_mut().find(|v| {
                        v.as_str().is_some_and(is_spice_analysis_directive)
                    }) {
                        *slot = serde_json::Value::String(active_cmd.clone());
                    } else {
                        arr.insert(0, serde_json::Value::String(active_cmd.clone()));
                    }
                }
                // Preserve existing trace entries verbatim when the analysis type is unchanged
                // (keeping dual AC gain/phase entries, cursors, colors, views). When the user
                // switched analysis (e.g. TRAN <-> AC), recompute `trace_type` flags via
                // `make_fresh_traces` while retaining per-signal metadata from the first entry.
                let mut kept: Vec<serde_json::Value> = Vec::new();
                let mut seen_sigs: Vec<String> = Vec::new();
                if let Some(existing_traces) = tab.get("traces").and_then(|v| v.as_array()) {
                    for tr in existing_traces {
                        if let Some(sig) = tr.get("signal").and_then(|v| v.as_str())
                            && let Some((_, col)) =
                                desired_signals.iter().find(|(d, _)| d.eq_ignore_ascii_case(sig))
                        {
                            if !analysis_changed {
                                kept.push(tr.clone());
                                if !seen_sigs.iter().any(|s| s.eq_ignore_ascii_case(sig)) {
                                    seen_sigs.push(sig.to_string());
                                }
                            } else if !seen_sigs.iter().any(|s| s.eq_ignore_ascii_case(sig)) {
                                seen_sigs.push(sig.to_string());
                                // Gather all existing entries for this signal (e.g. phase + gain
                                // in AC). Prefer a gain entry (bit 0x0008) for color/view, and
                                // merge distinct cursor* entries once (radio-button semantics:
                                // attach cursors only to the first generated trace, e.g. gain).
                                let matching: Vec<&serde_json::Map<String, serde_json::Value>> =
                                    existing_traces
                                        .iter()
                                        .filter_map(|t| t.as_object())
                                        .filter(|obj| {
                                            obj.get("signal")
                                                .and_then(|v| v.as_str())
                                                .is_some_and(|s| s.eq_ignore_ascii_case(sig))
                                        })
                                        .collect();
                                let preferred = matching
                                    .iter()
                                    .copied()
                                    .find(|obj| {
                                        obj.get("trace_type")
                                            .and_then(|v| v.as_u64())
                                            .is_some_and(|tt| (tt & 0x0008) != 0)
                                    })
                                    .or_else(|| matching.first().copied());
                                let mut cursors: Vec<(String, serde_json::Value)> = Vec::new();
                                for obj in &matching {
                                    for (k, v) in *obj {
                                        if k.starts_with("cursor")
                                            && !cursors.iter().any(|(ck, _)| ck == k)
                                        {
                                            cursors.push((k.clone(), v.clone()));
                                        }
                                    }
                                }
                                let y_base_override = preferred
                                    .and_then(|obj| obj.get("trace_type").and_then(|v| v.as_u64()))
                                    .map(|tt| (tt as u32) & 0x0013);
                                for (idx, mut fresh) in
                                    make_fresh_traces(sig, *col, y_base_override)
                                        .into_iter()
                                        .enumerate()
                                {
                                    if let Some(dst) = fresh.as_object_mut() {
                                        if let Some(src) = preferred {
                                            for (k, v) in src {
                                                if k != "trace_type"
                                                    && k != "signal"
                                                    && !k.starts_with("cursor")
                                                {
                                                    dst.insert(k.clone(), v.clone());
                                                }
                                            }
                                        }
                                        if idx == 0 {
                                            for (ck, cv) in &cursors {
                                                dst.insert(ck.clone(), cv.clone());
                                            }
                                        }
                                    }
                                    kept.push(fresh);
                                }
                            }
                        }
                    }
                }
                for (sig, col) in &desired_signals {
                    if !seen_sigs.iter().any(|s| s.eq_ignore_ascii_case(sig)) {
                        kept.extend(make_fresh_traces(sig, *col, None));
                    }
                }
                tab.insert("traces".into(), serde_json::Value::Array(kept));
                tab.insert("dottedSecondary".into(), serde_json::json!(st.dotted_secondary));
                if st.track_cursor || tab.contains_key("showTrackCursor") {
                    tab.insert("showTrackCursor".into(), serde_json::json!(st.track_cursor));
                }
                if save_smith_mode || tab.contains_key("smithMode") {
                    tab.insert("smithMode".into(), serde_json::json!(save_smith_mode));
                    if save_smith_mode {
                        tab.insert("smithZoom".into(), serde_json::json!(st.smith_zoom));
                        tab.insert("smithPanX".into(), serde_json::json!(st.smith_pan.0));
                        tab.insert("smithPanY".into(), serde_json::json!(st.smith_pan.1));
                        if !st.smith_stashed_traces.is_empty() {
                            let stashed: Vec<serde_json::Value> = st
                                .smith_stashed_traces
                                .iter()
                                .map(|s| {
                                    serde_json::json!({
                                        "vector": s.vector,
                                        "name": s.name,
                                        "base_type": s.base_type,
                                    })
                                })
                                .collect();
                            tab.insert(
                                "smithStashedTraces".into(),
                                serde_json::Value::Array(stashed),
                            );
                        } else {
                            tab.remove("smithStashedTraces");
                        }
                    } else {
                        tab.remove("smithZoom");
                        tab.remove("smithPanX");
                        tab.remove("smithPanY");
                        tab.remove("smithStashedTraces");
                    }
                }
                if st.show_legend {
                    if !tab.get("legend").is_some_and(|v| v.is_object()) {
                        tab.insert("legend".into(), serde_json::json!({ "x": 0.0, "y": 0.0 }));
                    }
                } else {
                    tab.remove("legend");
                }
            }
            if !self.user_defined_signals.is_empty() || patched.get("user_defined_signals").is_some() {
                patched["user_defined_signals"] = serde_json::json!(self.user_defined_signals);
            }
            patched
        } else {
            let mut traces = Vec::new();
            for (sig, col) in &desired_signals {
                traces.extend(make_fresh_traces(sig, *col, None));
            }
            let mut tab = serde_json::json!({
                "analysis": analysis_name,
                "commands": [active_cmd],
                "traces": traces,
                "dottedSecondary": st.dotted_secondary,
            });
            if st.track_cursor {
                tab["showTrackCursor"] = serde_json::json!(true);
            }
            if save_smith_mode {
                tab["smithMode"] = serde_json::json!(true);
                tab["smithZoom"] = serde_json::json!(st.smith_zoom);
                tab["smithPanX"] = serde_json::json!(st.smith_pan.0);
                tab["smithPanY"] = serde_json::json!(st.smith_pan.1);
                if !st.smith_stashed_traces.is_empty() {
                    tab["smithStashedTraces"] = serde_json::Value::Array(
                        st.smith_stashed_traces
                            .iter()
                            .map(|s| {
                                serde_json::json!({
                                    "vector": s.vector,
                                    "name": s.name,
                                    "base_type": s.base_type,
                                })
                            })
                            .collect(),
                    );
                }
            }
            if st.show_legend {
                tab["legend"] = serde_json::json!({ "x": 0.0, "y": 0.0 });
            }
            serde_json::json!({
                "version": 8,
                "tabs": [tab],
                "user_defined_signals": self.user_defined_signals,
                "custom_cursors": 1,
            })
        };
        let mut out = serde_json::to_string_pretty(&root).unwrap_or_else(|_| "{}".to_string());
        out.push('\n');
        out
    }

    pub fn record_workbook_saved(&mut self, path: PathBuf, json: &str) {
        self.workbook_path = Some(path);
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(json) {
            self.workbook_snapshot = Some((json.as_bytes().to_vec(), val));
        }
    }

    pub fn workbook_expected_bytes(&self, target: &Path) -> Option<&[u8]> {
        let same = self
            .workbook_path
            .as_deref()
            .is_some_and(|p| p == target);
        if same {
            self.workbook_snapshot.as_ref().map(|(b, _)| b.as_slice())
        } else {
            None
        }
    }

    /// Load a KiCad `.wbk` simulator workbook JSON string, deriving the analysis from `commands`
    /// first (`simulator_frame_ui.cpp:4215-4236`), preserving the original JSON snapshot for
    /// non-destructive saves, and updating analysis/probes/display settings.
    pub fn load_workbook_json(&mut self, text: &str) -> Result<String, String> {
        let root: serde_json::Value = serde_json::from_str(text)
            .map_err(|e| format!("Could not parse SPICE workbook: {e}"))?;
        let obj = root
            .as_object()
            .ok_or("SPICE workbook root must be a JSON object.")?;
        let tabs = obj
            .get("tabs")
            .and_then(|v| v.as_array())
            .ok_or("SPICE workbook is missing a 'tabs' array.")?;
        let first_tab = tabs
            .first()
            .and_then(|v| v.as_object())
            .ok_or("SPICE workbook has no analysis tabs.")?;

        let commands: Vec<String> = first_tab
            .get("commands")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().filter(|s| !s.trim().is_empty()))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();

        // Derive analysis from `commands` first (`simulator_frame_ui.cpp:4215-4236`), falling
        // back to `analysis` field only if no simulation command directive is present.
        let analysis = parse_workbook_analysis(
            &commands,
            first_tab.get("analysis").and_then(|v| v.as_str()),
        )
        .ok_or("SPICE workbook tab does not specify a supported analysis.")?;

        let mut probes: Vec<String> = Vec::new();
        if let Some(traces) = first_tab.get("traces").and_then(|v| v.as_array()) {
            for tr in traces {
                if let Some(sig) = tr
                    .get("signal")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    && !probes.iter().any(|p| p.eq_ignore_ascii_case(sig))
                {
                    probes.push(sig.to_string());
                }
            }
        }

        // Clear any stale results/zoom from an earlier run before installing the new workbook
        // so immediate Save uses the newly opened workbook's traces instead of prior waveforms.
        self.result = None;
        self.result_analysis = None;
        self.result_deck = None;
        self.warning = None;
        self.error = None;
        self.ui.borrow_mut().reset_zoom();

        self.analysis = analysis;
        self.analysis_overridden = true;
        // Persist the validated simulation directive separately (never `.kicad ...`) so it
        // survives empty decks, same-mode clicks, `TRAN -> AC -> TRAN` round-trips, and netlist
        // re-exports during Run / Rerun. Also collect `.save` lines for calculated traces.
        let directive = commands
            .iter()
            .find(|c| is_spice_analysis_directive(c))
            .cloned();
        let extra_directives: Vec<String> = commands
            .iter()
            .flat_map(|c| c.lines())
            .map(|l| l.trim_end_matches('\r'))
            .filter(|l| first_spice_token(l).as_deref() == Some(".save"))
            .map(str::to_string)
            .collect();
        self.workbook_directive = directive.clone();
        self.opened_workbook_directive = directive.clone().map(|d| (analysis, d));
        self.workbook_extra_directives = extra_directives.clone();
        let base = if !self.raw_deck.trim().is_empty() {
            self.raw_deck.clone()
        } else {
            self.deck.clone()
        };
        if !base.trim().is_empty() {
            let (_, rebuilt) = prepare_run_deck(
                &base,
                Some(analysis),
                analysis,
                directive.as_deref(),
                &extra_directives,
            );
            self.deck = rebuilt;
        }

        {
            let mut st = self.ui.borrow_mut();
            st.custom_probes = probes.clone();
            st.pending_current_probes.clear();
            if let Some(dotted) = first_tab.get("dottedSecondary").and_then(|v| v.as_bool()) {
                st.dotted_secondary = dotted;
            }
            st.track_cursor = first_tab
                .get("showTrackCursor")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            st.hover_x_frac = None;
            st.smith_mode = first_tab
                .get("smithMode")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if st.smith_mode {
                st.smith_zoom = first_tab
                    .get("smithZoom")
                    .and_then(|v| v.as_f64())
                    .filter(|z| z.is_finite() && *z > 0.0)
                    .map(|z| z.clamp(1.0, 50.0))
                    .unwrap_or(1.0);
                st.smith_pan = if st.smith_zoom <= 1.0 + 1e-6 {
                    (0.0, 0.0)
                } else {
                    (
                        first_tab
                            .get("smithPanX")
                            .and_then(|v| v.as_f64())
                            .filter(|v| v.is_finite())
                            .unwrap_or(0.0),
                        first_tab
                            .get("smithPanY")
                            .and_then(|v| v.as_f64())
                            .filter(|v| v.is_finite())
                            .unwrap_or(0.0),
                    )
                };
                st.smith_stashed_traces = first_tab
                    .get("smithStashedTraces")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|item| {
                                let vector = item
                                    .get("vector")
                                    .and_then(|v| v.as_str())
                                    .or_else(|| item.as_str())
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())?
                                    .to_string();
                                let name = item
                                    .get("name")
                                    .or_else(|| item.get("display"))
                                    .and_then(|v| v.as_str())
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                                    .map(str::to_string)
                                    .unwrap_or_else(|| vector.clone());
                                let base_type = item
                                    .get("base_type")
                                    .and_then(|v| v.as_i64())
                                    .unwrap_or(0);
                                Some(SmithStashedTrace {
                                    vector,
                                    name,
                                    base_type,
                                })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
            } else {
                st.smith_zoom = 1.0;
                st.smith_pan = (0.0, 0.0);
                st.smith_stashed_traces.clear();
            }
            if let Some(leg) = first_tab.get("legend") {
                st.show_legend = !matches!(leg, serde_json::Value::Bool(false) | serde_json::Value::Null);
            } else {
                st.show_legend = false;
            }
        }

        self.user_defined_signals = root
            .get("user_defined_signals")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        self.workbook_snapshot = Some((text.as_bytes().to_vec(), root));

        let label = match analysis {
            SpiceAnalysis::Transient => "TRAN",
            SpiceAnalysis::AcSweep => "AC",
            SpiceAnalysis::DcSweep => "DC",
            SpiceAnalysis::Batch(kind) => kind.names().1,
            SpiceAnalysis::OperatingPoint => "OP",
        };
        let msg = if probes.is_empty() {
            format!("Loaded workbook ({label})")
        } else {
            format!("Loaded workbook ({label}, {} trace(s))", probes.len())
        };
        self.set_export_notice(true, msg.clone());
        Ok(msg)
    }

    pub fn toggle_netlist(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        st.show_netlist = !st.show_netlist;
        st.show_netlist
    }

    pub fn set_netlist(&self, on: bool) {
        self.ui.borrow_mut().show_netlist = on;
    }

    pub fn toggle_console(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        st.show_console = !st.show_console;
        st.show_console
    }

    pub fn set_console(&self, on: bool) {
        self.ui.borrow_mut().show_console = on;
    }

    pub fn toggle_side_panel(&self) -> bool {
        let mut st = self.ui.borrow_mut();
        st.show_side_panel = !st.show_side_panel;
        st.show_side_panel
    }

    pub fn set_side_panel(&self, on: bool) {
        self.ui.borrow_mut().show_side_panel = on;
    }

    pub fn set_export_notice(&self, ok: bool, msg: String) {
        self.ui.borrow_mut().export_notice = Some((ok, msg));
    }

    /// Render the current visible simulation waveforms to PNG bytes, recording any error in
    /// `export_notice`. Shared by `export_png`, `exportToClipboard`, and `exportPlotToSchematic`.
    pub fn render_plot_png_bytes(&self) -> Result<Vec<u8>, String> {
        let Some(res) = self.result.as_ref() else {
            let msg = "No simulation results to export.".to_string();
            self.ui.borrow_mut().export_notice = Some((false, msg.clone()));
            return Err(msg);
        };
        let (
            show_phase,
            show_legend,
            dotted_secondary,
            dark_mode,
            view_x0,
            view_x1,
            view_y0,
            view_y1,
            cursors,
            smith_mode,
            smith_zoom,
            smith_pan,
        ) = {
            let st = self.ui.borrow();
            (
                st.show_phase,
                st.show_legend,
                st.dotted_secondary,
                st.dark_mode_plots,
                st.view_x0,
                st.view_x1,
                st.view_y0,
                st.view_y1,
                st.cursors_enabled.then_some((st.c1_frac, st.c2_frac)),
                st.smith_mode,
                st.smith_zoom,
                st.smith_pan,
            )
        };
        let rendered = if smith_mode && is_sparam_waveforms(&res.waveforms) {
            let deck_src = self.result_deck.as_deref().unwrap_or(&self.deck);
            let port_z0s = parse_smith_port_impedances_opt(deck_src);
            let z0 = parse_smith_reference_impedance(deck_src);
            render_smith_plot_png_opt(
                &res.waveforms,
                &port_z0s,
                z0,
                show_legend,
                dark_mode,
                smith_zoom,
                smith_pan,
                cursors,
                1200,
                600,
            )
        } else {
            render_spice_plot_png_xy(
                &res.waveforms,
                show_phase,
                show_legend,
                dotted_secondary,
                dark_mode,
                view_x0,
                view_x1,
                view_y0,
                view_y1,
                cursors,
                1200,
                600,
            )
        };
        match rendered {
            Ok(bytes) => Ok(bytes),
            Err(e) => {
                self.ui.borrow_mut().export_notice = Some((false, e.clone()));
                Err(e)
            }
        }
    }

    /// Export the current simulation results to CSV next to `source_schematic` (or temp dir),
    /// recording the status banner in `SpicePlotUi::export_notice`.
    pub fn export_csv(&self) -> Result<PathBuf, String> {
        let Some(res) = self.result.as_ref() else {
            let msg = "No simulation results to export.".to_string();
            self.ui.borrow_mut().export_notice = Some((false, msg.clone()));
            return Err(msg);
        };
        let dir = self
            .source_schematic
            .as_deref()
            .and_then(|p| p.parent())
            .filter(|d| d.is_dir())
            .map(PathBuf::from)
            .unwrap_or_else(spice_temp_base);
        let stem = self
            .source_schematic
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("spice");
        let export_analysis = self.result_analysis.unwrap_or(self.analysis);
        let smith_mode = self.ui.borrow().smith_mode;
        let filtered = smith_filtered_result(res, smith_mode);
        match write_spice_csv(&dir, stem, export_analysis, &filtered) {
            Ok(path) => {
                self.ui.borrow_mut().export_notice =
                    Some((true, format!("Exported {}", path.display())));
                Ok(path)
            }
            Err(e) => {
                self.ui.borrow_mut().export_notice = Some((false, e.clone()));
                Err(e)
            }
        }
    }

    /// Render the current visible simulation waveforms to PNG and save next to
    /// `source_schematic` (or temp dir), recording the status banner in `export_notice`.
    pub fn export_png(&self) -> Result<PathBuf, String> {
        let png = self.render_plot_png_bytes()?;
        let dir = self
            .source_schematic
            .as_deref()
            .and_then(|p| p.parent())
            .filter(|d| d.is_dir())
            .map(PathBuf::from)
            .unwrap_or_else(spice_temp_base);
        let stem = self
            .source_schematic
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("spice");
        let export_analysis = self.result_analysis.unwrap_or(self.analysis);
        match write_spice_png(&dir, stem, export_analysis, &png) {
            Ok(path) => {
                self.ui.borrow_mut().export_notice =
                    Some((true, format!("Exported {}", path.display())));
                Ok(path)
            }
            Err(e) => {
                self.ui.borrow_mut().export_notice = Some((false, e.clone()));
                Err(e)
            }
        }
    }

    pub fn clear_tuning(&mut self) {
        let mut st = self.ui.borrow_mut();
        st.tuner_overrides.clear();
        st.selected_tuners.clear();
        st.custom_probes.clear();
        st.pending_current_probes.clear();
    }

    /// Reset per-schematic simulation state (deck, results, console log, tuner overrides, and
    /// custom probes) when switching to a different schematic root. Returns `true` if the root changed.
    pub fn switch_root(&mut self, root: Option<PathBuf>) -> bool {
        if self.source_schematic.as_ref() == root.as_ref() {
            return false;
        }
        self.source_schematic = root;
        self.workbook_path = None;
        self.workbook_snapshot = None;
        self.workbook_directive = None;
        self.opened_workbook_directive = None;
        self.workbook_extra_directives.clear();
        self.user_defined_signals.clear();
        self.analysis_overridden = false;
        self.raw_deck.clear();
        self.deck.clear();
        self.result = None;
        self.result_analysis = None;
        self.result_deck = None;
        self.last_log.clear();
        self.warning = None;
        self.probe_warning = None;
        self.error = None;
        self.running = false;
        self.clear_tuning();
        self.ui.borrow_mut().reset_zoom();
        true
    }
}

/// Parse a SPICE numeric value with standard engineering suffixes (`f`, `p`, `n`, `u`, `m`,
/// `k`, `meg`, `g`, `t`, case-insensitive, optional trailing unit letters like `ohm`/`F`/`H`).
pub fn parse_spice_value(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() || s.starts_with('{') || s.contains('=') {
        return None;
    }
    let bytes = s.as_bytes();
    let mut i = 0;
    if matches!(bytes.get(i), Some(b'+' | b'-')) {
        i += 1;
    }
    let mut has_digit = false;
    while matches!(bytes.get(i), Some(b'0'..=b'9')) {
        has_digit = true;
        i += 1;
    }
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            has_digit = true;
            i += 1;
        }
    }
    if !has_digit {
        return None;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        let exp_start = i;
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let mut has_exp_digit = false;
        while matches!(bytes.get(i), Some(b'0'..=b'9')) {
            has_exp_digit = true;
            i += 1;
        }
        if !has_exp_digit {
            i = exp_start;
        }
    }
    let num: f64 = s[..i].parse().ok()?;
    if !num.is_finite() {
        return None;
    }
    let suffix = s[i..].trim().to_ascii_lowercase();
    let mult = if suffix.is_empty()
        || suffix == "ohm"
        || suffix == "ohms"
        || suffix == "hz"
        || suffix == "s"
        || suffix == "v"
        || suffix == "h"
    {
        1.0
    } else if suffix == "f" {
        // Bare 'f' in SPICE is femto (1e-15), e.g. 10f = 10 fF
        1e-15
    } else if suffix.starts_with("meg") {
        1e6
    } else if suffix.starts_with("mil") {
        25.4e-6
    } else if suffix.starts_with('t') {
        1e12
    } else if suffix.starts_with('g') {
        1e9
    } else if suffix.starts_with('k') {
        1e3
    } else if suffix.starts_with('m') {
        1e-3
    } else if suffix.starts_with('u') {
        1e-6
    } else if suffix.starts_with('n') {
        1e-9
    } else if suffix.starts_with('p') {
        1e-12
    } else if suffix.starts_with('f') {
        1e-15
    } else {
        return None;
    };
    let val = num * mult;
    val.is_finite().then_some(val)
}

/// Format a positive physical value in ngspice-compatible notation with no spaces.
pub fn format_spice_value(v: f64) -> String {
    let a = v.abs();
    if a >= 1e9 {
        format!("{:.4}g", v / 1e9)
    } else if a >= 1e6 {
        format!("{:.4}meg", v / 1e6)
    } else if a >= 1e3 {
        format!("{:.4}k", v / 1e3)
    } else if a >= 1.0 {
        format!("{:.4}", v)
    } else if a >= 1e-3 {
        format!("{:.4}m", v * 1e3)
    } else if a >= 1e-6 {
        format!("{:.4}u", v * 1e6)
    } else if a >= 1e-9 {
        format!("{:.4}n", v * 1e9)
    } else if a >= 1e-12 {
        format!("{:.4}p", v * 1e12)
    } else {
        format!("{:.4e}", v)
    }
}

/// Extract top-level tunable passive components (`R`, `C`, `L`) from a SPICE deck,
/// skipping line 0 (title), comments, `.subckt ... .ends`, and `.control ... .endc`.
pub fn extract_tunable_components(deck: &str) -> Vec<TunableComponent> {
    let mut out = Vec::new();
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;

    for (line_idx, raw_line) in deck.lines().enumerate() {
        let line = raw_line.trim();
        if line_idx == 0 && !line.starts_with('*') && !line.starts_with('.') {
            continue;
        }
        if line.is_empty() || line.starts_with('*') || line.starts_with(';') || line.starts_with('+') {
            continue;
        }
        if line.starts_with('.') {
            if let Some(tok) = first_spice_token(line) {
                match tok.as_str() {
                    ".subckt" => subckt_depth += 1,
                    ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
                    ".control" => control_depth += 1,
                    ".endc" => control_depth = control_depth.saturating_sub(1),
                    _ => {}
                }
            }
            continue;
        }
        if subckt_depth > 0 || control_depth > 0 {
            continue;
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 4 {
            continue;
        }
        let refdes = tokens[0];
        let unit = match refdes.chars().next().unwrap_or_default().to_ascii_lowercase() {
            'r' => "Ω",
            'c' => "F",
            'l' => "H",
            _ => continue,
        };
        if let Some(nominal) = parse_spice_value(tokens[3]).filter(|&v| v > 0.0) {
            out.push(TunableComponent {
                refdes: refdes.to_string(),
                nominal,
                unit,
            });
        }
    }
    out
}

/// Apply live component tuner value overrides (`R`/`C`/`L`) and optional custom node probes
/// (`.print <mode> v(node) ...`) to a prepared SPICE deck without mutating `.subckt` bodies.
/// Format a probe or user-defined signal expression for ngspice `.print <kind> <expr>`.
/// Returns `(print_token, needs_save_all)`:
/// - Plain node names (`out`) become `v(out)`.
/// - Calculated expressions (`v(in) - v(out)`, `(v(in)-v(out))/1k`, `abs(v(out))`) have whitespace
///   compacted so ngspice emits one column header instead of splitting on spaces, prepend `0+`
///   when starting with `(` (ngspice `.print` rejects a leading `(`), and set `needs_save_all = true`
///   so plain decks without `.save all` retain all operand vectors.
/// True when a probe or expression references a non-voltage-source device current `I(<dev>)`
/// (e.g. `I(R1)`, `I(C1)`, `I(L1)`, `I(D1)`), which requires `.probe alli` in batch ngspice so
/// `<dev>#branch` is populated.
fn probe_needs_current_directive(probe: &str) -> bool {
    let bytes = probe.as_bytes();
    let mut i = 0;
    while i + 2 < bytes.len() {
        let is_i = bytes[i].eq_ignore_ascii_case(&b'i');
        let boundary = i == 0 || !(bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if is_i && boundary && bytes[i + 1] == b'(' {
            let start = i + 2;
            if let Some(rel_end) = probe[start..].find(')') {
                let inner = probe[start..start + rel_end].trim();
                let first = inner.chars().next().unwrap_or_default().to_ascii_lowercase();
                if !inner.is_empty() && first != 'v' {
                    return true;
                }
                i = start + rel_end + 1;
                continue;
            }
        }
        i += 1;
    }
    false
}
/// the entire compound expression instead of rejecting a leading `(` or stopping/mis-expanding
/// after a leading `V(...)` / `I(...)` term (e.g. `I(V1)*2`, `I(V1)*V(/in)`, `V(/in,/out)*2`,
/// `V(/out)+V(/in,/out)*2`). Also escapes any user-typed leading `0+` so `0+I(V1)*2` stays
/// distinct from `I(V1)*2` after stripping one synthetic `0+`.
fn needs_zero_plus_prefix(compact: &str) -> bool {
    if compact.starts_with('(') || compact.starts_with("0+") {
        return true;
    }
    let lower = compact.to_ascii_lowercase();
    if lower.starts_with("v(") {
        return !is_single_wrapped_call(compact, "v(");
    }
    if lower.starts_with("i(") {
        return !is_single_wrapped_call(compact, "i(");
    }
    false
}

/// True for plain ASCII SPICE identifiers (`[A-Za-z][A-Za-z0-9_]*`) that ngspice `.print`
/// parses safely without quotes even after a comma inside `min(...)`/`max(...)`.
fn is_plain_spice_ident(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Quote unquoted non-identifier node arguments (e.g. `/in`, `+5V`, `3V3`, `Net-_R1-Pad1_`) inside
/// `v(...)` / `V(...)` calls in compound `.print` expressions.
/// ngspice's `.print` parser rewrites only the first argument of multi-argument functions like
/// `max(v(/in),v(/out))` or `max(v(vcc),v(+5V))`, causing `PPerror` unless quoted.
fn quote_hierarchical_v_args(expr: &str) -> String {
    let bytes = expr.as_bytes();
    let mut out = String::with_capacity(expr.len() + 8);
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            out.push(b as char);
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !prev_is_ident && (b == b'v' || b == b'V') && bytes.get(i + 1) == Some(&b'(') {
            let inner_start = i + 2;
            let mut depth = 1usize;
            let mut j = inner_start;
            let mut inner_q: Option<u8> = None;
            while j < bytes.len() && depth > 0 {
                let c = bytes[j];
                if let Some(q) = inner_q {
                    if c == q {
                        inner_q = None;
                    }
                } else if c == b'"' || c == b'\'' {
                    inner_q = Some(c);
                } else if c == b'(' {
                    depth += 1;
                } else if c == b')' {
                    depth -= 1;
                }
                j += 1;
            }
            if depth == 0 {
                out.push(b as char);
                out.push('(');
                let inner = &expr[inner_start..j - 1];
                for (k, arg) in inner.split(',').enumerate() {
                    if k > 0 {
                        out.push(',');
                    }
                    let a = arg.trim();
                    if !a.is_empty()
                        && !is_plain_spice_ident(a)
                        && !a.starts_with('"')
                        && !a.starts_with('\'')
                    {
                        out.push('"');
                        out.push_str(a);
                        out.push('"');
                    } else {
                        out.push_str(a);
                    }
                }
                out.push(')');
                i = j;
                continue;
            }
        }
        let ch = expr[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Undo `quote_hierarchical_v_args` on restored `.print` probe names so `max(V("/in"),V("+5V"))`
/// displays as the user's typed `max(V(/in),V(+5V))`.
fn unquote_hierarchical_v_args(expr: &str) -> String {
    let bytes = expr.as_bytes();
    let mut out = String::with_capacity(expr.len());
    let mut i = 0usize;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            out.push(b as char);
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_quote = Some(b);
            out.push(b as char);
            i += 1;
            continue;
        }
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !prev_is_ident && (b == b'v' || b == b'V') && bytes.get(i + 1) == Some(&b'(') {
            let inner_start = i + 2;
            let mut depth = 1usize;
            let mut j = inner_start;
            let mut inner_q: Option<u8> = None;
            while j < bytes.len() && depth > 0 {
                let c = bytes[j];
                if let Some(q) = inner_q {
                    if c == q {
                        inner_q = None;
                    }
                } else if c == b'"' || c == b'\'' {
                    inner_q = Some(c);
                } else if c == b'(' {
                    depth += 1;
                } else if c == b')' {
                    depth -= 1;
                }
                j += 1;
            }
            if depth == 0 {
                out.push(b as char);
                out.push('(');
                let inner = &expr[inner_start..j - 1];
                for (k, arg) in inner.split(',').enumerate() {
                    if k > 0 {
                        out.push(',');
                    }
                    let a = arg.trim();
                    if let Some(unq) = a.strip_prefix('"').and_then(|s| s.strip_suffix('"'))
                        && !is_plain_spice_ident(unq)
                    {
                        out.push_str(unq);
                    } else {
                        out.push_str(a);
                    }
                }
                out.push(')');
                i = j;
                continue;
            }
        }
        let ch = expr[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn format_probe_for_print(raw: &str, is_user_signal: bool, is_sp: bool) -> Option<(String, bool)> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    // Any bare node name (not a user-defined signal, no `(`, and not `@...`) wraps as `v(...)`
    // regardless of punctuation such as `/out`, `out-1`, or `+3V3` so node names are never
    // misinterpreted as arithmetic. User-defined signals (even paren-free ones like `out*2`,
    // `time*2`, `in-out`, or `"/out"-"in"`) take the expression path directly.
    if !is_user_signal && !t.contains('(') && !t.starts_with('@') {
        // S-parameter vectors (`S_1_1`, `s_2_1`) in `.sp` decks are raw ngspice vectors, not node
        // voltages; preserve them bare and request `.save all` only when the deck is `.sp`.
        if is_sp && parse_sparam_ports(t).is_some() {
            return Some((t.to_string(), true));
        }
        return Some((format!("v({t})"), false));
    }
    let compact: String = t.split_whitespace().collect();
    let is_plain_vi = !is_user_signal
        && (is_single_wrapped_call(&compact, "v(") || is_single_wrapped_call(&compact, "i("));
    let needs_save_all = !is_plain_vi;
    let quoted = if is_plain_vi {
        compact
    } else {
        quote_hierarchical_v_args(&compact)
    };
    let token = if needs_zero_plus_prefix(&quoted) {
        format!("0+{quoted}")
    } else {
        quoted
    };
    Some((token, needs_save_all))
}

fn strip_synthetic_zero_plus(name: &str) -> String {
    let stripped = if let Some(rest) = name.strip_prefix("0+")
        && needs_zero_plus_prefix(rest)
    {
        rest
    } else {
        name
    };
    unquote_hierarchical_v_args(stripped)
}

pub fn apply_tuner_and_probes(
    deck: &str,
    analysis: SpiceAnalysis,
    overrides: &[(String, f64)],
    custom_probes: &[String],
) -> String {
    apply_tuner_and_probes_with_user_signals(deck, analysis, overrides, custom_probes, &[])
}

pub fn apply_tuner_and_probes_with_user_signals(
    deck: &str,
    analysis: SpiceAnalysis,
    overrides: &[(String, f64)],
    custom_probes: &[String],
    user_defined_signals: &[String],
) -> String {
    apply_tuner_and_probes_with_pending(
        deck,
        analysis,
        overrides,
        custom_probes,
        user_defined_signals,
        &[],
    )
}

pub fn apply_tuner_and_probes_with_pending(
    deck: &str,
    analysis: SpiceAnalysis,
    overrides: &[(String, f64)],
    custom_probes: &[String],
    user_defined_signals: &[String],
    pending_current_probes: &[String],
) -> String {
    if overrides.is_empty() && custom_probes.is_empty() {
        return deck.to_string();
    }
    let is_sp = deck_has_sparam_directive(deck);
    let print_kind = if is_sp {
        Some("sp")
    } else {
        match analysis {
            SpiceAnalysis::Transient => Some("tran"),
            SpiceAnalysis::AcSweep => Some("ac"),
            SpiceAnalysis::DcSweep => Some("dc"),
            SpiceAnalysis::OperatingPoint | SpiceAnalysis::Batch(_) => None,
        }
    };
    // Emit one `.print` card per probe so an unsupported KiCad signal (e.g. `P(R15)` or
    // `abs(v1:power)`) only drops itself instead of blanking valid sibling probes on the same line.
    // Prefix inference (`I(LED1)` -> `I(DLED1)`) runs ONLY for `pending_current_probes` picked
    // before the first Run so existing workbook `I(V1)` is never retargeted to an unrelated `RV1`
    //.
    let mut needs_save_all = is_sp && !custom_probes.is_empty();
    let mut resolved_probes: Vec<String> = Vec::with_capacity(custom_probes.len());
    let mut custom_print_lines: Vec<String> = match print_kind {
        Some(kind) if !custom_probes.is_empty() => custom_probes
            .iter()
            .filter_map(|n| {
                let is_user = is_registered_user_signal(n, user_defined_signals);
                let is_pending = pending_current_probes
                    .iter()
                    .any(|p| p.eq_ignore_ascii_case(n));
                let effective_probe = if !is_user && is_pending {
                    let compact: String = n.split_whitespace().collect();
                    if is_single_wrapped_call(&compact, "i(") {
                        let inner = &compact[2..compact.len() - 1];
                        resolve_current_probe_in_deck(deck, inner).ok()?
                    } else {
                        n.clone()
                    }
                } else {
                    n.clone()
                };
                if resolved_probes
                    .iter()
                    .any(|e| e.eq_ignore_ascii_case(&effective_probe))
                {
                    return None;
                }
                let (expr, calc) = format_probe_for_print(&effective_probe, is_user, is_sp)?;
                if calc {
                    needs_save_all = true;
                }
                resolved_probes.push(effective_probe);
                Some(format!(".print {kind} {expr}"))
            })
            .collect(),
        _ => Vec::new(),
    };
    let has_save_all = deck.lines().any(|l| {
        let mut toks = strip_spice_inline_comment(l.trim()).split_whitespace();
        toks.next().is_some_and(|t| t.eq_ignore_ascii_case(".save"))
            && toks.next().is_some_and(|t| t.eq_ignore_ascii_case("all"))
    });
    if needs_save_all && !has_save_all {
        custom_print_lines.insert(0, ".save all".to_string());
    }
    let needs_probe_alli = resolved_probes
        .iter()
        .any(|p| probe_needs_current_directive(p));
    let has_probe_alli = deck.lines().any(|l| {
        let mut toks = strip_spice_inline_comment(l.trim()).split_whitespace();
        toks.next().is_some_and(|t| t.eq_ignore_ascii_case(".probe"))
            && toks.any(|t| t.eq_ignore_ascii_case("alli"))
    });
    if needs_probe_alli && !has_probe_alli && !custom_print_lines.is_empty() {
        custom_print_lines.insert(0, ".probe alli".to_string());
    }

    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    let mut out_lines: Vec<String> = Vec::new();
    let mut inserted_print = false;
    let mut skip_print_cont = false;

    for (line_idx, raw_line) in deck.lines().enumerate() {
        let trimmed = raw_line.trim();
        if line_idx == 0 && !trimmed.starts_with('*') && !trimmed.starts_with('.') {
            out_lines.push(raw_line.to_string());
            continue;
        }
        if skip_print_cont {
            if trimmed.starts_with('+') {
                continue;
            }
            if is_spice_continuation_spacer(trimmed) {
                out_lines.push(raw_line.to_string());
                continue;
            }
            skip_print_cont = false;
        }
        if trimmed.starts_with('.') {
            if let Some(tok) = first_spice_token(trimmed) {
                match tok.as_str() {
                    ".subckt" => subckt_depth += 1,
                    ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
                    ".control" => control_depth += 1,
                    ".endc" => control_depth = control_depth.saturating_sub(1),
                    ".print" if subckt_depth == 0 && control_depth == 0 && !custom_print_lines.is_empty() => {
                        let card_kind = trimmed.split_whitespace().nth(1);
                        let matches_active = match (print_kind, card_kind) {
                            (Some(want), Some(got)) => got.eq_ignore_ascii_case(want),
                            (Some(_), None) => true,
                            (None, _) => false,
                        };
                        if matches_active {
                            if !inserted_print {
                                out_lines.extend(custom_print_lines.iter().cloned());
                                inserted_print = true;
                            }
                            skip_print_cont = true;
                            continue;
                        }
                    }
                    ".end" if subckt_depth == 0 && control_depth == 0 => {
                        if !inserted_print {
                            out_lines.extend(custom_print_lines.iter().cloned());
                            inserted_print = true;
                        }
                        out_lines.push(raw_line.to_string());
                        continue;
                    }
                    _ => {}
                }
            }
            out_lines.push(raw_line.to_string());
            continue;
        }

        if subckt_depth == 0
            && control_depth == 0
            && !overrides.is_empty()
            && !trimmed.is_empty()
            && !trimmed.starts_with('*')
            && !trimmed.starts_with(';')
            && !trimmed.starts_with('+')
        {
            let mut tokens: Vec<String> = trimmed.split_whitespace().map(|s| s.to_string()).collect();
            if tokens.len() >= 4 {
                if let Some((_, val)) = overrides
                    .iter()
                    .find(|(r, _)| r.eq_ignore_ascii_case(&tokens[0]))
                {
                    if *val > 0.0 && val.is_finite() {
                        tokens[3] = format_spice_value(*val);
                        out_lines.push(tokens.join(" "));
                        continue;
                    }
                }
            }
        }
        out_lines.push(raw_line.to_string());
    }

    if !inserted_print && !custom_print_lines.is_empty() {
        out_lines.extend(custom_print_lines);
    }
    let mut out = out_lines.join("\n");
    out.push('\n');
    out
}

/// Format an engineering value compactly for waveform axis readouts.
fn fmt_eng(v: f64) -> String {
    fmt_eng_to(v, f64::INFINITY)
}
/// The same with as many digits as it takes to tell values apart that are `step` from one another.
fn fmt_eng_to(v: f64, step: f64) -> String {
    let a = v.abs();
    if a == 0.0 {
        return "0".into();
    }
    let scales = [
        (1e6, "M", 2),
        (1e3, "k", 2),
        (1.0, "", 3),
        (1e-3, "m", 2),
        (1e-6, "u", 2),
        (1e-9, "n", 2),
        (1e-12, "p", 2),
        (1e-15, "f", 2),
        (1e-18, "a", 2),
    ];
    let Some((scale, unit, least)) = scales.into_iter().find(|s| a >= s.0) else {
        let exp_scale = 10.0_f64.powf(a.log10().floor());
        let digits = if step > 0.0 && step.is_finite() {
            (exp_scale / step).log10().ceil().clamp(2.0, 9.0) as usize
        } else {
            2
        };
        return format!("{v:.digits$e}");
    };
    let most = if step > 0.0 && step.is_finite() { (scale / step).log10().ceil().clamp(0.0, 9.0) as usize } else { 0 };
    format!("{:.*}{unit}", most.max(least), v / scale)
}

/// Pick the number of fixed fractional digits needed to keep labels `step` apart distinct and
/// accurate (e.g. Bode dB and phase ticks at high vertical zoom).
pub fn fixed_decimals_for_step(step: f64, min_decimals: usize, max_decimals: usize) -> usize {
    if !step.is_finite() || step <= 0.0 {
        return min_decimals;
    }
    let needed = (-(step * 0.2).log10()).ceil().max(0.0) as usize;
    needed.clamp(min_decimals, max_decimals)
}

/// Extract the effective scroll-zoom delta in pixels: when `shift` is held, Linux X11 and Windows
/// remap vertical wheel notches to horizontal (`dx = original_y, dy = 0`), so pick whichever of
/// `dx` and `dy` has the larger magnitude while preserving its sign.
pub fn scroll_zoom_delta(dx: f64, dy: f64, shift: bool) -> f64 {
    if shift && dx.abs() > dy.abs() {
        dx
    } else {
        dy
    }
}

/// Snap tiny floating-point residuals on computed linear grid ticks (e.g. `1.8 - 0.75 * 2.4 =
/// 2.22e-16`) to exact `0.0` so gridlines at zero label `"0"` instead of `"222.04a"`, without
/// altering `fmt_eng_to` globally for real small values like `1 Hz` on a `1 Hz..1 GHz` Bode sweep.
pub fn snap_linear_grid_tick(val: f64, step: f64) -> f64 {
    if step.is_finite() && step > 0.0 && val.abs() < step * 1e-4 {
        0.0
    } else {
        val
    }
}

/// Returns true when visible waveforms represent a complex AC frequency sweep suitable for a
/// dual-axis log-frequency Bode plot (magnitude dB + phase degrees).
pub fn is_bode_plot(waveforms: &[SpiceWaveform]) -> bool {
    let mut has_complex = false;
    for wf in waveforms.iter().filter(|w| w.visible && !w.x.is_empty()) {
        if wf.is_complex() {
            has_complex = true;
            if wf.x.iter().any(|&xv| !xv.is_finite() || xv <= 0.0) {
                return false;
            }
        }
    }
    has_complex
}

/// First sample at or beyond the target in sweep order, or x.len() past the end.
fn sweep_index(x: &[f64], target: f64) -> usize {
    if x.last() < x.first() {
        x.partition_point(|&v| v > target)
    } else {
        x.partition_point(|&v| v < target)
    }
}

/// Linearly interpolate `y` at `target_x` over a monotonic (ascending or descending) waveform axis.
pub fn sample_waveform_at(x: &[f64], y: &[f64], target_x: f64) -> Option<f64> {
    if x.is_empty() || x.len() != y.len() || !target_x.is_finite() {
        return None;
    }
    let idx = sweep_index(x, target_x);
    if idx == 0 || idx == x.len() || x[idx] == target_x {
        return Some(y[idx.min(x.len() - 1)]);
    }
    let (x0, x1) = (x[idx - 1], x[idx]);
    let (y0, y1) = (y[idx - 1], y[idx]);
    let span = x1 - x0;
    if span.abs() < 1e-18 {
        return Some(y0);
    }
    let t = (target_x - x0) / span;
    Some(y0 + t * (y1 - y0))
}

/// Interpolate a Bode magnitude curve in display coordinates (`log10(freq)`, `dB`) so cursor
/// readouts agree with the drawn straight segments between frequency samples.
fn sample_bode_db_at(x: &[f64], mag: &[f64], target_x: f64) -> Option<f64> {
    if x.is_empty() || x.len() != mag.len() || !target_x.is_finite() || target_x <= 0.0 {
        return None;
    }
    let idx = sweep_index(x, target_x);
    if idx == 0 || idx == x.len() || x[idx] == target_x {
        return Some(SpiceWaveform::mag_db(mag[idx.min(x.len() - 1)]));
    }
    let (x0, x1) = (x[idx - 1], x[idx]);
    let (db0, db1) = (SpiceWaveform::mag_db(mag[idx - 1]), SpiceWaveform::mag_db(mag[idx]));
    if x0 <= 0.0 || x1 <= 0.0 {
        return Some(db0);
    }
    let (lx0, lx1) = (x0.log10(), x1.log10());
    let span = lx1 - lx0;
    if span.abs() < 1e-18 {
        return Some(db0);
    }
    let t = (target_x.log10() - lx0) / span;
    Some(db0 + t * (db1 - db0))
}

/// Interpolate a Bode phase curve in `log10(freq)` using shortest-arc circular wrapping so
/// transitions across `±180°` (e.g. `+179°` to `-179°`) stay near `±180°` instead of crossing `0°`.
fn sample_bode_phase_at(x: &[f64], phase_deg: &[f64], target_x: f64) -> Option<f64> {
    if x.is_empty() || x.len() != phase_deg.len() || !target_x.is_finite() || target_x <= 0.0 {
        return None;
    }
    let idx = sweep_index(x, target_x);
    if idx == 0 || idx == x.len() || x[idx] == target_x {
        return Some(phase_deg[idx.min(x.len() - 1)]);
    }
    let (x0, x1) = (x[idx - 1], x[idx]);
    let (p0, p1) = (phase_deg[idx - 1], phase_deg[idx]);
    if x0 <= 0.0 || x1 <= 0.0 {
        return Some(p0);
    }
    let (lx0, lx1) = (x0.log10(), x1.log10());
    let span = lx1 - lx0;
    if span.abs() < 1e-18 {
        return Some(p0);
    }
    let t = (target_x.log10() - lx0) / span;
    let delta = (p1 - p0 + 180.0).rem_euclid(360.0) - 180.0;
    let mut wrapped = (p0 + t * delta + 180.0).rem_euclid(360.0) - 180.0;
    if (wrapped - (-180.0)).abs() < 1e-9 && (p0 > 0.0 || p1 > 0.0) {
        wrapped = 180.0;
    }
    Some(wrapped)
}

#[derive(Debug, Clone, PartialEq)]
pub struct CursorSignalReadout {
    pub name: String,
    pub color: u32,
    pub y1: f64,
    pub y2: f64,
    pub dy: f64,
    pub phase1_deg: Option<f64>,
    pub phase2_deg: Option<f64>,
    pub dphase_deg: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CursorReadout {
    pub x_label: String,
    pub is_bode: bool,
    pub x1: f64,
    pub x2: f64,
    pub dx: f64,
    pub inv_dx: Option<f64>,
    pub signals: Vec<CursorSignalReadout>,
}

/// Zoom a normalized display-X window `[x0, x1]` around `anchor_frac ∈ [0, 1]` by `factor`
/// (`factor < 1.0` zooms in, `factor > 1.0` zooms out), keeping the anchored point fixed.
pub fn zoom_x_window(x0: f64, x1: f64, anchor_frac: f64, factor: f64) -> (f64, f64) {
    const MIN_SPAN: f64 = 1e-4;
    let cur0 = x0.clamp(0.0, 1.0 - MIN_SPAN);
    let cur1 = x1.clamp(cur0 + MIN_SPAN, 1.0);
    let cur_span = (cur1 - cur0).max(MIN_SPAN);
    let a = anchor_frac.clamp(0.0, 1.0);
    let anchor_u = cur0 + a * cur_span;
    let new_span = (cur_span * factor).clamp(MIN_SPAN, 1.0);
    let new0 = (anchor_u - a * new_span).clamp(0.0, 1.0 - new_span);
    (new0, (new0 + new_span).min(1.0))
}

/// Compute the visible `(min_x, max_x, is_bode)` range for the normalized X zoom window `[view_x0, view_x1]`.
pub fn visible_x_bounds(
    waveforms: &[SpiceWaveform],
    view_x0: f64,
    view_x1: f64,
) -> Option<(f64, f64, bool)> {
    let mut full_min = f64::INFINITY;
    let mut full_max = f64::NEG_INFINITY;
    for wf in waveforms.iter().filter(|w| w.visible && !w.x.is_empty()) {
        for &xv in &wf.x {
            full_min = full_min.min(xv);
            full_max = full_max.max(xv);
        }
    }
    if !full_min.is_finite() || !full_max.is_finite() {
        return None;
    }
    let bode = is_bode_plot(waveforms);
    let v0 = view_x0.clamp(0.0, 1.0);
    let v1 = view_x1.clamp(v0, 1.0);
    if v0 <= 1e-9 && v1 >= 1.0 - 1e-9 {
        return Some((full_min, full_max, bode));
    }
    if bode && full_min > 0.0 && full_max > full_min {
        let lmin = full_min.log10();
        let lspan = full_max.log10() - lmin;
        return Some((
            10.0_f64.powf(lmin + v0 * lspan),
            10.0_f64.powf(lmin + v1 * lspan),
            true,
        ));
    }
    let span = full_max - full_min;
    Some((full_min + v0 * span, full_min + v1 * span, bode))
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Format visible SPICE waveforms (or `.op` node operating points) as RFC 4180 CSV.
/// Merge differing grids in the first nonconstant trace's direction. Interpolate
/// only inside each trace's measured range, leaving other cells empty.
pub fn format_spice_csv(result: &SpiceRunResult) -> Result<String, String> {
    let visible: Vec<&SpiceWaveform> = result
        .waveforms
        .iter()
        .filter(|w| w.visible && !w.x.is_empty())
        .collect();
    if !visible.is_empty() {
        let bode = is_bode_plot(&result.waveforms);
        let x_label = visible
            .iter()
            .find(|w| !w.x_label.is_empty())
            .map(|w| w.x_label.as_str())
            .unwrap_or("x");

        // Use exact X grid when all visible waveforms share the same X points; otherwise merge.
        let shared_grid = visible.iter().all(|w| w.x == visible[0].x);
        let grid: Vec<f64> = if shared_grid {
            visible[0].x.clone()
        } else {
            let mut all_x: Vec<f64> = visible
                .iter()
                .flat_map(|w| w.x.iter().copied())
                .filter(|x| x.is_finite())
                .collect();
            all_x.sort_by(|a, b| a.total_cmp(b));
            all_x.dedup();
            if let Some(w) = visible.iter().find(|w| w.x.first() != w.x.last())
                && w.x.last() < w.x.first()
            {
                all_x.reverse();
            }
            all_x
        };

        let mut out = String::new();
        out.push_str(&csv_escape(x_label));
        for wf in &visible {
            if bode && wf.is_complex() {
                out.push(',');
                out.push_str(&csv_escape(&format!("{}_mag_db", wf.name)));
                out.push(',');
                out.push_str(&csv_escape(&format!("{}_phase_deg", wf.name)));
            } else {
                out.push(',');
                out.push_str(&csv_escape(&wf.name));
            }
        }
        out.push('\n');

        for (row_idx, &xv) in grid.iter().enumerate() {
            out.push_str(&format!("{xv:.12e}"));
            for wf in &visible {
                let first = wf.x[0];
                let last = wf.x[wf.x.len() - 1];
                if !shared_grid && !(first.min(last)..=first.max(last)).contains(&xv) {
                    out.push_str(if bode && wf.is_complex() { ",," } else { "," });
                    continue;
                }
                if bode && wf.is_complex() {
                    let db = if shared_grid {
                        Some(SpiceWaveform::mag_db(wf.y[row_idx]))
                    } else {
                        sample_bode_db_at(&wf.x, &wf.y, xv)
                    };
                    let ph = if shared_grid {
                        wf.phase_deg.get(row_idx).copied()
                    } else {
                        sample_bode_phase_at(&wf.x, &wf.phase_deg, xv)
                    };
                    out.push(',');
                    if let Some(v) = db {
                        out.push_str(&format!("{v:.6}"));
                    }
                    out.push(',');
                    if let Some(p) = ph {
                        out.push_str(&format!("{p:.4}"));
                    }
                } else {
                    let val = if shared_grid {
                        wf.y.get(row_idx).copied()
                    } else {
                        sample_waveform_at(&wf.x, &wf.y, xv)
                    };
                    out.push(',');
                    if let Some(v) = val {
                        out.push_str(&format!("{v:.12e}"));
                    }
                }
            }
            out.push('\n');
        }
        return Ok(out);
    }

    if !result.op_values.is_empty() {
        let mut out = String::from("node,value\n");
        for (k, v) in &result.op_values {
            out.push_str(&csv_escape(k));
            out.push(',');
            out.push_str(&format!("{v:.12e}\n"));
        }
        return Ok(out);
    }

    Err("No visible waveforms or operating-point values to export.".into())
}

/// Write visible SPICE waveforms (or `.op` values) to a non-clobbering CSV file in `dir`.
pub fn write_spice_csv(
    dir: &Path,
    stem: &str,
    analysis: SpiceAnalysis,
    result: &SpiceRunResult,
) -> Result<PathBuf, String> {
    let csv = format_spice_csv(result)?;
    let mode = match analysis {
        SpiceAnalysis::OperatingPoint => "op",
        SpiceAnalysis::Transient => "tran",
        SpiceAnalysis::AcSweep => "ac",
        SpiceAnalysis::DcSweep => "dc",
        SpiceAnalysis::Batch(kind) => kind.names().0,
    };
    let clean_stem: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' })
        .collect();
    let base_stem = if clean_stem.is_empty() { "spice" } else { clean_stem.as_str() };
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Cannot create export directory {}: {e}", dir.display()))?;

    for idx in 1..=9999u32 {
        let name = if idx == 1 {
            format!("{base_stem}_spice_{mode}.csv")
        } else {
            format!("{base_stem}_spice_{mode}_{idx}.csv")
        };
        let path = dir.join(name);
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(csv.as_bytes())
                    .map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Cannot create {}: {e}", path.display())),
        }
    }
    Err("Too many existing SPICE CSV exports in destination folder.".into())
}

/// Shared plot coordinate mapping used by both the GPUI canvas painter and the PNG exporter
/// so bounds, Bode dB widening, log-frequency mapping, and phase axis never drift apart.
#[derive(Debug, Clone, Copy)]
struct PlotFrame {
    min_x: f64,
    max_x: f64,
    min_y: f64,
    max_y: f64,
    min_i: f64,
    max_i: f64,
    span_x: f64,
    span_y: f64,
    span_i: f64,
    has_current_axis: bool,
    log_min: f64,
    log_span: f64,
    bode: bool,
    x0: f64,
    y0: f64,
    pw: f64,
    ph: f64,
    view_y0: f64,
    view_y1: f64,
}

fn widen_and_zoom_y(mut min_y: f64, mut max_y: f64, bode: bool, vy0: f64, vy1: f64) -> (f64, f64, f64) {
    let raw_span_y = max_y - min_y;
    let scale_y = min_y.abs().max(max_y.abs());
    if bode && raw_span_y < 10.0 {
        let mid = 0.5 * (min_y + max_y);
        min_y = mid - 5.0;
        max_y = mid + 5.0;
    } else if raw_span_y <= 0.0 || raw_span_y <= 1e-12 * scale_y {
        let pad = if scale_y == 0.0 || scale_y >= 1.0 {
            1.0
        } else {
            0.1 * scale_y
        };
        let mid = 0.5 * (min_y + max_y);
        min_y = mid - pad;
        max_y = mid + pad;
    }
    if vy0 > 1e-9 || vy1 < 1.0 - 1e-9 {
        let base_span = (max_y - min_y).max(0.0);
        let zmin = min_y + vy0 * base_span;
        let zmax = min_y + vy1 * base_span;
        min_y = zmin;
        max_y = zmax;
    }
    let span_y = (max_y - min_y).max(0.0);
    (min_y, max_y, span_y)
}

impl PlotFrame {
    #[allow(clippy::too_many_arguments)]
    fn compute(
        waveforms: &[SpiceWaveform],
        view_x0: f64,
        view_x1: f64,
        x0: f64,
        y0: f64,
        pw: f64,
        ph: f64,
    ) -> Option<Self> {
        Self::compute_xy(waveforms, view_x0, view_x1, 0.0, 1.0, x0, y0, pw, ph)
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_xy(
        waveforms: &[SpiceWaveform],
        view_x0: f64,
        view_x1: f64,
        view_y0: f64,
        view_y1: f64,
        x0: f64,
        y0: f64,
        pw: f64,
        ph: f64,
    ) -> Option<Self> {
        let zoomed = view_x0 > 1e-6 || view_x1 < 1.0 - 1e-6;
        let (min_x, max_x, bode) = visible_x_bounds(waveforms, view_x0, view_x1)?;
        let vy0 = view_y0.clamp(0.0, 1.0 - 1e-6);
        let vy1 = view_y1.clamp(vy0 + 1e-6, 1.0);

        // KiCad `SIM_VIEW::GetAxisSlot` (`sim_plot_tab.cpp:1740-1756`): for non-AC analyses,
        // scale current traces on a dedicated right-hand Y axis whenever both current and
        // non-current traces are visible. AC Bode always shares the dB axis.
        let has_current = !bode
            && waveforms
                .iter()
                .any(|w| w.visible && !w.x.is_empty() && is_current_trace(&w.name));
        let has_non_current = !bode
            && waveforms
                .iter()
                .any(|w| w.visible && !w.x.is_empty() && !is_current_trace(&w.name));
        let (min_y, max_y, span_y, min_i, max_i, span_i, has_current_axis) =
            if has_current && has_non_current {
                if let (Some((p0, p1)), Some((c0, c1))) = (
                    visible_y_bounds_filtered(waveforms, min_x, max_x, false, zoomed, |w| {
                        !is_current_trace(&w.name)
                    }),
                    visible_y_bounds_filtered(waveforms, min_x, max_x, false, zoomed, |w| {
                        is_current_trace(&w.name)
                    }),
                ) {
                    let (my0, my1, sy) = widen_and_zoom_y(p0, p1, false, vy0, vy1);
                    let (mi0, mi1, si) = widen_and_zoom_y(c0, c1, false, vy0, vy1);
                    (my0, my1, sy, mi0, mi1, si, true)
                } else {
                    let (y0_raw, y1_raw) = visible_y_bounds(waveforms, min_x, max_x, bode, zoomed)?;
                    let (my0, my1, sy) = widen_and_zoom_y(y0_raw, y1_raw, bode, vy0, vy1);
                    (my0, my1, sy, my0, my1, sy, false)
                }
            } else {
                let (y0_raw, y1_raw) = visible_y_bounds(waveforms, min_x, max_x, bode, zoomed)?;
                let (my0, my1, sy) = widen_and_zoom_y(y0_raw, y1_raw, bode, vy0, vy1);
                (my0, my1, sy, my0, my1, sy, false)
            };

        let span_x = (max_x - min_x).max(0.0);
        let log_min = if bode { min_x.log10() } else { 0.0 };
        let log_span = if bode { (max_x.log10() - log_min).max(0.0) } else { 1.0 };
        Some(Self {
            min_x,
            max_x,
            min_y,
            max_y,
            min_i,
            max_i,
            span_x,
            span_y,
            span_i,
            has_current_axis,
            log_min,
            log_span,
            bode,
            x0,
            y0,
            pw: pw.max(1.0),
            ph: ph.max(1.0),
            view_y0: vy0,
            view_y1: vy1,
        })
    }

    fn x_to_px(&self, xv: f64) -> f64 {
        let u = if self.bode {
            if self.log_span <= 0.0 || !self.log_span.is_finite() {
                0.5
            } else {
                (xv.max(1e-18).log10() - self.log_min) / self.log_span
            }
        } else if self.span_x <= 0.0 || !self.span_x.is_finite() {
            0.5
        } else {
            (xv - self.min_x) / self.span_x
        };
        self.x0 + u * self.pw
    }

    fn y_to_px(&self, yv: f64) -> f64 {
        let u = if self.span_y <= 0.0 || !self.span_y.is_finite() {
            0.5
        } else {
            (yv - self.min_y) / self.span_y
        };
        self.y0 + (1.0 - u) * self.ph
    }

    fn y_to_px_for(&self, yv: f64, is_current: bool) -> f64 {
        if is_current && self.has_current_axis {
            let u = if self.span_i <= 0.0 || !self.span_i.is_finite() {
                0.5
            } else {
                (yv - self.min_i) / self.span_i
            };
            self.y0 + (1.0 - u) * self.ph
        } else {
            self.y_to_px(yv)
        }
    }

    fn phase_to_px(&self, deg: f64) -> f64 {
        let frac = (deg + 180.0) / 360.0;
        let v_span = (self.view_y1 - self.view_y0).max(1e-6);
        let u = (frac - self.view_y0) / v_span;
        self.y0 + (1.0 - u) * self.ph
    }
}

fn rgba_from_hex(hex: u32, alpha: u8) -> [u8; 4] {
    [((hex >> 16) & 0xFF) as u8, ((hex >> 8) & 0xFF) as u8, (hex & 0xFF) as u8, alpha]
}

fn blend_px(img: &mut image::RgbaImage, x: i32, y: i32, clip: (i32, i32, i32, i32), col: [u8; 4]) {
    if x < clip.0 || x >= clip.2 || y < clip.1 || y >= clip.3 {
        return;
    }
    let dst = img.get_pixel_mut(x as u32, y as u32);
    let a = col[3] as u32;
    if a == 255 {
        *dst = image::Rgba(col);
    } else if a > 0 {
        let inv = 255 - a;
        dst.0[0] = ((col[0] as u32 * a + dst.0[0] as u32 * inv) / 255) as u8;
        dst.0[1] = ((col[1] as u32 * a + dst.0[1] as u32 * inv) / 255) as u8;
        dst.0[2] = ((col[2] as u32 * a + dst.0[2] as u32 * inv) / 255) as u8;
        dst.0[3] = 255;
    }
}

/// Exact Liang-Barsky parametric line clipping against `[xmin, xmax] × [ymin, ymax]` so
/// zoomed-in traces with both endpoints outside the viewport enter/exit at exact coordinates.
fn clip_segment(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    xmin: f64,
    ymin: f64,
    xmax: f64,
    ymax: f64,
) -> Option<(f64, f64, f64, f64)> {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [(-dx, x0 - xmin), (dx, xmax - x0), (-dy, y0 - ymin), (dy, ymax - y0)] {
        if p.abs() < 1e-15 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    Some((x0 + t0 * dx, y0 + t0 * dy, x0 + t1 * dx, y0 + t1 * dy))
}

/// Emit pixel-length dashes (`dash_on` px drawn, `dash_off` px gap) along `(x0, y0) -> (x1, y1)`,
/// carrying `phase` across consecutive segments so sparse zoomed-in traces never vanish and
/// dash density is independent of sample spacing.
fn dash_segment_pixels(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    dash_on: f64,
    dash_off: f64,
    phase: &mut f64,
    mut emit: impl FnMut(f64, f64, f64, f64),
) {
    let dx = x1 - x0;
    let dy = y1 - y0;
    let len = dx.hypot(dy);
    if !len.is_finite() || len < 1e-6 {
        return;
    }
    let period = (dash_on + dash_off).max(1.0);
    let mut dist = 0.0;
    let mut p = phase.rem_euclid(period);
    while dist < len {
        if p < dash_on {
            let step = (dash_on - p).min(len - dist);
            let t0 = dist / len;
            let t1 = (dist + step) / len;
            emit(x0 + dx * t0, y0 + dy * t0, x0 + dx * t1, y0 + dy * t1);
            dist += step;
            p = (p + step).rem_euclid(period);
        } else {
            let step = (period - p).min(len - dist);
            dist += step;
            p = (p + step).rem_euclid(period);
        }
    }
    *phase = p;
}

fn draw_line_clipped(
    img: &mut image::RgbaImage,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    clip: (i32, i32, i32, i32),
    col: [u8; 4],
    thick: bool,
) {
    if !x0.is_finite() || !y0.is_finite() || !x1.is_finite() || !y1.is_finite() {
        return;
    }
    let Some((cx0, cy0, cx1, cy1)) = clip_segment(
        x0,
        y0,
        x1,
        y1,
        clip.0 as f64,
        clip.1 as f64,
        (clip.2 - 1).max(clip.0) as f64,
        (clip.3 - 1).max(clip.1) as f64,
    ) else {
        return;
    };
    let dx = cx1 - cx0;
    let dy = cy1 - cy0;
    let steps = dx.abs().max(dy.abs()).ceil().clamp(1.0, 8192.0) as i32;
    for i in 0..=steps {
        let t = i as f64 / steps as f64;
        let px = (cx0 + dx * t).round() as i32;
        let py = (cy0 + dy * t).round() as i32;
        blend_px(img, px, py, clip, col);
        if thick {
            blend_px(img, px, py + 1, clip, col);
            blend_px(img, px + 1, py, clip, col);
        }
    }
}

fn draw_png_text(
    img: &mut image::RgbaImage,
    text: &str,
    x: f64,
    y_center: f64,
    height_px: f64,
    clip: (i32, i32, i32, i32),
    col: [u8; 4],
) {
    for stroke in crate::canvas::letter_lines(text, 0.0) {
        for pair in stroke.windows(2) {
            draw_line_clipped(
                img,
                x + pair[0][0] * height_px,
                y_center + pair[0][1] * height_px,
                x + pair[1][0] * height_px,
                y_center + pair[1][1] * height_px,
                clip,
                col,
                false,
            );
        }
    }
}

/// Render the current SPICE waveforms to PNG bytes using the shared `PlotFrame` bounds &
/// point mapping, exact Liang-Barsky segment clipping, axis ticks/units, optional legend,
/// Bode magnitude/phase axes, dotted secondary traces, dark/light palette, and cursors.
#[allow(clippy::too_many_arguments)]
pub fn render_spice_plot_png(
    waveforms: &[SpiceWaveform],
    show_phase: bool,
    show_legend: bool,
    dotted_secondary: bool,
    dark_mode: bool,
    view_x0: f64,
    view_x1: f64,
    cursors: Option<(f64, f64)>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    render_spice_plot_png_xy(
        waveforms,
        show_phase,
        show_legend,
        dotted_secondary,
        dark_mode,
        view_x0,
        view_x1,
        0.0,
        1.0,
        cursors,
        width,
        height,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_spice_plot_png_xy(
    waveforms: &[SpiceWaveform],
    show_phase: bool,
    show_legend: bool,
    dotted_secondary: bool,
    dark_mode: bool,
    view_x0: f64,
    view_x1: f64,
    view_y0: f64,
    view_y1: f64,
    cursors: Option<(f64, f64)>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    if width < 160 || height < 120 {
        return Err("PNG plot dimensions must be at least 160x120.".into());
    }
    let has_drawable = waveforms.iter().any(|w| w.visible && !w.x.is_empty());
    if !has_drawable {
        return Err("No visible waveforms to export as PNG.".into());
    }
    let bode_preview = is_bode_plot(waveforms);
    let label_h = (height as f64 / 52.0).clamp(8.0, 12.0);
    let thick_traces = height >= 360;

    // Precompute bounds (independent of pixel size) so left/right margins fit the widest axis
    // labels without clipping or colliding with the plot area.
    let preview_frame =
        PlotFrame::compute_xy(waveforms, view_x0, view_x1, view_y0, view_y1, 0.0, 0.0, 100.0, 100.0)
            .ok_or_else(|| "No finite waveform range to export as PNG.".to_string())?;
    let y_step = preview_frame.span_y / 4.0;
    let visible_wfs: Vec<&SpiceWaveform> = waveforms
        .iter()
        .filter(|w| w.visible && !w.x.is_empty())
        .collect();
    let left_wfs: Vec<&SpiceWaveform> = if preview_frame.has_current_axis {
        visible_wfs
            .iter()
            .copied()
            .filter(|w| !is_current_trace(&w.name))
            .collect()
    } else {
        visible_wfs.clone()
    };
    let y_unit = if preview_frame.bode {
        " dB"
    } else if !left_wfs.is_empty() && left_wfs.iter().all(|w| track_signal_unit(&w.name) == "A") {
        "A"
    } else if !left_wfs.is_empty() && left_wfs.iter().all(|w| track_signal_unit(&w.name) == "V") {
        "V"
    } else {
        ""
    };
    let db_prec = fixed_decimals_for_step(y_step, 1, 6);
    let y_labels: Vec<String> = (0..=4)
        .map(|i| {
            let frac = i as f64 / 4.0;
            let y_val = preview_frame.max_y - frac * preview_frame.span_y;
            if preview_frame.bode {
                format!("{y_val:.db_prec$} dB")
            } else {
                let y_snapped = snap_linear_grid_tick(y_val, y_step);
                format!("{}{y_unit}", fmt_eng_to(y_snapped, y_step))
            }
        })
        .collect();
    let phase_min = -180.0 + preview_frame.view_y0 * 360.0;
    let phase_max = -180.0 + preview_frame.view_y1 * 360.0;
    let phase_step = (phase_max - phase_min) / 4.0;
    let phase_prec = fixed_decimals_for_step(phase_step, 0, 6);
    let phase_labels: Vec<String> = if bode_preview && show_phase {
        (0..=4)
            .map(|i| {
                let frac = i as f64 / 4.0;
                let deg = phase_max - frac * (phase_max - phase_min);
                format!("{deg:+.phase_prec$} deg")
            })
            .collect()
    } else {
        Vec::new()
    };
    let current_labels: Vec<String> = if preview_frame.has_current_axis {
        let i_step = preview_frame.span_i / 4.0;
        (0..=4)
            .map(|i| {
                let frac = i as f64 / 4.0;
                let iv = snap_linear_grid_tick(preview_frame.max_i - frac * preview_frame.span_i, i_step);
                format!("{}A", fmt_eng_to(iv, i_step))
            })
            .collect()
    } else {
        Vec::new()
    };
    let max_left_w = y_labels
        .iter()
        .map(|s| crate::canvas::text_width(s) * label_h)
        .fold(0.0_f64, f64::max);
    let pad_l = (max_left_w + 18.0).clamp(56.0, (width as f64) * 0.3);
    let pad_r = if bode_preview && show_phase {
        let phase_w = phase_labels
            .iter()
            .map(String::as_str)
            .chain(std::iter::once("Phase (deg)"))
            .map(|s| crate::canvas::text_width(s) * label_h)
            .fold(0.0_f64, f64::max);
        (phase_w + 18.0).clamp(74.0, (width as f64) * 0.25)
    } else if preview_frame.has_current_axis {
        let cur_w = current_labels
            .iter()
            .map(String::as_str)
            .map(|s| crate::canvas::text_width(s) * label_h)
            .fold(0.0_f64, f64::max);
        (cur_w + 18.0).clamp(64.0, (width as f64) * 0.25)
    } else {
        28.0
    };
    // Lay out legend entries into wrapped rows within `[pad_l .. width - pad_r]` so long or
    // numerous trace names never clip off the right edge or disappear.
    let legend_row_h = (label_h + 7.0).max(16.0);
    let legend_avail_w = (width as f64 - pad_l - pad_r).max(60.0);
    let mut legend_rows: Vec<Vec<(u32, &str, f64)>> = Vec::new();
    if show_legend {
        let mut cur_row: Vec<(u32, &str, f64)> = Vec::new();
        let mut cur_w = 0.0_f64;
        for wf in &visible_wfs {
            let text_w = crate::canvas::text_width(&wf.name) * label_h;
            let item_w = 14.0 + text_w + 16.0;
            if !cur_row.is_empty() && cur_w + item_w > legend_avail_w {
                legend_rows.push(cur_row);
                cur_row = Vec::new();
                cur_w = 0.0;
            }
            cur_row.push((wf.color, wf.name.as_str(), item_w));
            cur_w += item_w;
        }
        if !cur_row.is_empty() {
            legend_rows.push(cur_row);
        }
    }
    let pad_t = if show_legend && !legend_rows.is_empty() {
        (10.0 + legend_rows.len() as f64 * legend_row_h + 8.0).min((height as f64) * 0.45)
    } else {
        22.0
    };
    let pad_b = 40.0;
    let pw = (width as f64 - pad_l - pad_r).max(1.0);
    let ph = (height as f64 - pad_t - pad_b).max(1.0);
    let frame = PlotFrame::compute_xy(waveforms, view_x0, view_x1, view_y0, view_y1, pad_l, pad_t, pw, ph)
        .ok_or_else(|| "No finite waveform range to export as PNG.".to_string())?;

    let bg = if dark_mode { [0x15, 0x18, 0x1E, 255] } else { [0xFF, 0xFF, 0xFF, 255] };
    let grid = if dark_mode { [0x2B, 0x31, 0x3C, 255] } else { [0xD0, 0xD4, 0xDC, 255] };
    let fg = if dark_mode { [0xC9, 0xD1, 0xD9, 255] } else { [0x24, 0x29, 0x2F, 255] };
    let mut img = image::RgbaImage::from_pixel(width, height, image::Rgba(bg));

    let full_clip = (0, 0, width as i32, height as i32);
    // Include the exact right (`pad_l + pw`) and bottom (`pad_t + ph`) edges so traces at
    // `min_y` and the bottom/right gridlines are never clipped off by 1 pixel.
    let plot_clip = (
        pad_l.floor() as i32,
        pad_t.floor() as i32,
        ((pad_l + pw).ceil() as i32 + 1).min(width as i32),
        ((pad_t + ph).ceil() as i32 + 1).min(height as i32),
    );

    // Gridlines (4 horizontal + linear or logarithmic decade vertical lines) + axis ticks.
    let x_label_raw = visible_wfs
        .iter()
        .find(|w| !w.x_label.is_empty())
        .map(|w| w.x_label.as_str())
        .unwrap_or("");
    let x_unit = if x_label_raw.eq_ignore_ascii_case("time") {
        "s"
    } else if x_label_raw.eq_ignore_ascii_case("v-sweep") {
        "V"
    } else if x_label_raw.eq_ignore_ascii_case("i-sweep") {
        "A"
    } else {
        ""
    };
    let x_step = frame.span_x / 4.0;
    for i in 0..=4 {
        let frac = i as f64 / 4.0;
        let gy = pad_t + frac * ph;
        draw_line_clipped(&mut img, pad_l, gy, pad_l + pw, gy, plot_clip, grid, false);
        let y_lbl = &y_labels[i];
        let lw = crate::canvas::text_width(y_lbl) * label_h;
        draw_png_text(&mut img, y_lbl, (pad_l - lw - 8.0).max(4.0), gy, label_h, full_clip, fg);

        if frame.bode && show_phase {
            let p_lbl = &phase_labels[i];
            draw_png_text(&mut img, p_lbl, pad_l + pw + 8.0, gy, label_h, full_clip, fg);
        } else if frame.has_current_axis {
            let c_lbl = &current_labels[i];
            draw_png_text(&mut img, c_lbl, pad_l + pw + 8.0, gy, label_h, full_clip, fg);
        }

        if !frame.bode {
            let gx = pad_l + frac * pw;
            draw_line_clipped(&mut img, gx, pad_t, gx, pad_t + ph, plot_clip, grid, false);
            let x_val = snap_linear_grid_tick(frame.min_x + frac * frame.span_x, x_step);
            let x_lbl = format!("{}{x_unit}", fmt_eng_to(x_val, x_step));
            let xw = crate::canvas::text_width(&x_lbl) * label_h;
            let tx = (gx - xw * 0.5).clamp(4.0, (width as f64 - xw - 4.0).max(4.0));
            draw_png_text(&mut img, &x_lbl, tx, pad_t + ph + 14.0, label_h, full_clip, fg);
        }
    }
    if frame.bode {
        let d0 = frame.log_min.floor() as i32;
        let d1 = (frame.log_min + frame.log_span).ceil() as i32;
        let whole_decades: Vec<f64> = if frame.log_span > 0.0 {
            (d0..=d1)
                .filter_map(|d| {
                    let frac = (d as f64 - frame.log_min) / frame.log_span;
                    (-0.001..=1.001).contains(&frac).then(|| 10.0_f64.powi(d))
                })
                .collect()
        } else {
            vec![frame.min_x]
        };
        let mut ticks: Vec<f64> = whole_decades.clone();
        // When zoomed inside fewer than 2 whole decades, add 2x and 5x sub-decade ticks so
        // vertical gridlines and frequency labels never disappear.
        if whole_decades.len() < 2 {
            for d in (d0 - 1)..=(d1 + 1) {
                let base = 10.0_f64.powi(d);
                for mult in [2.0, 5.0] {
                    let f = base * mult;
                    if f >= frame.min_x * (1.0 - 1e-6) && f <= frame.max_x * (1.0 + 1e-6) {
                        ticks.push(f);
                    }
                }
            }
        }
        ticks.push(frame.min_x);
        ticks.push(frame.max_x);
        ticks.sort_by(|a, b| a.total_cmp(b));
        ticks.dedup_by(|a, b| (*a - *b).abs() <= b.abs() * 1e-6);

        let mut placed_x: Vec<(f64, f64)> = Vec::new();
        let freq_step = (frame.max_x - frame.min_x) / 20.0;
        for f in ticks {
            let gx = frame.x_to_px(f).clamp(pad_l, pad_l + pw);
            draw_line_clipped(&mut img, gx, pad_t, gx, pad_t + ph, plot_clip, grid, false);
            let x_lbl = format!("{}Hz", fmt_eng_to(f, freq_step));
            let xw = crate::canvas::text_width(&x_lbl) * label_h;
            let tx = (gx - xw * 0.5).clamp(4.0, (width as f64 - xw - 4.0).max(4.0));
            let overlaps = placed_x.iter().any(|&(a, b)| tx < b + 6.0 && tx + xw + 6.0 > a);
            if !overlaps {
                draw_png_text(&mut img, &x_lbl, tx, pad_t + ph + 14.0, label_h, full_clip, fg);
                placed_x.push((tx, tx + xw));
            }
        }
        draw_png_text(&mut img, "Mag (dB)", 6.0, 10.0, label_h * 0.9, full_clip, fg);
        if show_phase {
            let hdr = "Phase (deg)";
            let hw = crate::canvas::text_width(hdr) * (label_h * 0.9);
            draw_png_text(
                &mut img,
                hdr,
                (width as f64 - hw - 6.0).max(4.0),
                10.0,
                label_h * 0.9,
                full_clip,
                fg,
            );
        }
    } else if !x_label_raw.is_empty() {
        let xw = crate::canvas::text_width(x_label_raw) * (label_h * 0.9);
        draw_png_text(
            &mut img,
            x_label_raw,
            (pad_l + (pw - xw) * 0.5).max(4.0),
            pad_t + ph + 28.0,
            label_h * 0.9,
            full_clip,
            fg,
        );
    }

    // Wrapped legend rows along top margin when `show_legend` is enabled.
    if show_legend {
        for (row_idx, row) in legend_rows.iter().enumerate() {
            let mut lx = pad_l;
            let ly = 14.0 + row_idx as f64 * legend_row_h;
            for &(hex, name, item_w) in row {
                let col = rgba_from_hex(hex, 255);
                for dy in -3..=3 {
                    draw_line_clipped(
                        &mut img,
                        lx,
                        ly + dy as f64,
                        lx + 10.0,
                        ly + dy as f64,
                        full_clip,
                        col,
                        false,
                    );
                }
                draw_png_text(&mut img, name, lx + 14.0, ly, label_h, full_clip, fg);
                lx += item_w;
            }
        }
    }

    // Waveforms (primary traces + optional Bode phase), clipped with Liang-Barsky and dashed
    // in pixel lengths across the visible portion so sparse zoomed traces never disappear.
    let (dash_on, dash_off) = if thick_traces { (8.0, 5.0) } else { (6.0, 4.0) };
    let clip_f = (
        plot_clip.0 as f64,
        plot_clip.1 as f64,
        (plot_clip.2 - 1).max(plot_clip.0) as f64,
        (plot_clip.3 - 1).max(plot_clip.1) as f64,
    );
    for wf in waveforms.iter().filter(|w| w.visible && !w.x.is_empty()) {
        let col = rgba_from_hex(wf.color, 255);
        let is_cur = is_current_trace(&wf.name);
        if wf.x.len() == 1 {
            let val = if frame.bode && wf.is_complex() { SpiceWaveform::mag_db(wf.y[0]) } else { wf.y[0] };
            let sx = frame.x_to_px(wf.x[0]).round() as i32;
            let sy = frame.y_to_px_for(val, is_cur).round() as i32;
            for yy in (sy - 3)..=(sy + 3) {
                for xx in (sx - 3)..=(sx + 3) {
                    blend_px(&mut img, xx, yy, plot_clip, col);
                }
            }
            if frame.bode
                && show_phase
                && wf.is_complex()
                && let Some(&deg) = wf.phase_deg.first()
            {
                let pcol = rgba_from_hex(wf.color, 0xA8);
                let py = frame.phase_to_px(deg).round() as i32;
                for yy in (py - 2)..=(py + 2) {
                    for xx in (sx - 2)..=(sx + 2) {
                        blend_px(&mut img, xx, yy, plot_clip, pcol);
                    }
                }
            }
            continue;
        }
        let dot_primary = dotted_secondary && is_cur;
        let mut prev: Option<(f64, f64)> = None;
        let mut dash_phase = 0.0;
        for (&xv, &yv) in wf.x.iter().zip(wf.y.iter()) {
            let val = if frame.bode && wf.is_complex() { SpiceWaveform::mag_db(yv) } else { yv };
            let sx = frame.x_to_px(xv);
            let sy = frame.y_to_px_for(val, is_cur);
            if let Some((px0, py0)) = prev {
                if dot_primary {
                    if let Some((cx0, cy0, cx1, cy1)) =
                        clip_segment(px0, py0, sx, sy, clip_f.0, clip_f.1, clip_f.2, clip_f.3)
                    {
                        dash_segment_pixels(
                            cx0,
                            cy0,
                            cx1,
                            cy1,
                            dash_on,
                            dash_off,
                            &mut dash_phase,
                            |ax, ay, bx, by| {
                                draw_line_clipped(
                                    &mut img,
                                    ax,
                                    ay,
                                    bx,
                                    by,
                                    plot_clip,
                                    col,
                                    thick_traces,
                                );
                            },
                        );
                    }
                } else {
                    draw_line_clipped(&mut img, px0, py0, sx, sy, plot_clip, col, thick_traces);
                }
            }
            prev = Some((sx, sy));
        }

        if frame.bode && show_phase && wf.is_complex() {
            let pcol = rgba_from_hex(wf.color, 0xA8);
            let mut prev_p: Option<(f64, f64, f64)> = None;
            let mut phase_dash = 0.0;
            for (&xv, &deg) in wf.x.iter().zip(wf.phase_deg.iter()) {
                let sx = frame.x_to_px(xv);
                let sy = frame.phase_to_px(deg);
                if let Some((px0, py0, prev_deg)) = prev_p
                    && (deg - prev_deg).abs() <= 180.0
                {
                    if dotted_secondary {
                        if let Some((cx0, cy0, cx1, cy1)) =
                            clip_segment(px0, py0, sx, sy, clip_f.0, clip_f.1, clip_f.2, clip_f.3)
                        {
                            dash_segment_pixels(
                                cx0,
                                cy0,
                                cx1,
                                cy1,
                                dash_on,
                                dash_off,
                                &mut phase_dash,
                                |ax, ay, bx, by| {
                                    draw_line_clipped(&mut img, ax, ay, bx, by, plot_clip, pcol, false);
                                },
                            );
                        }
                    } else {
                        draw_line_clipped(&mut img, px0, py0, sx, sy, plot_clip, pcol, false);
                    }
                }
                prev_p = Some((sx, sy, deg));
            }
        }
    }

    // Optional C1 / C2 measurement cursors.
    if let Some((c1_frac, c2_frac)) = cursors {
        let c1_col = rgba_from_hex(0x3B82F6, 255);
        let c2_col = rgba_from_hex(0xF59E0B, 255);
        for (frac, col) in [(c1_frac, c1_col), (c2_frac, c2_col)] {
            if let Some(at) = to_view(frac, view_x0, view_x1) {
                let cx = pad_l + at * pw;
                draw_line_clipped(&mut img, cx, pad_t, cx, pad_t + ph, plot_clip, col, false);
            }
        }
    }

    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::write_image(
        encoder,
        img.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("Failed encoding SPICE plot PNG: {e}"))?;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Smith Chart math, cursor readout & PNG export (KiCad 17.4 `smith_math.h`)
// ---------------------------------------------------------------------------

/// True when `deck` has an active top-level `.sp` S-parameter analysis directive.
pub fn deck_has_sparam_directive(deck: &str) -> bool {
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    for line in deck.lines() {
        let Some(tok) = first_spice_token(line) else {
            continue;
        };
        match tok.as_str() {
            ".subckt" => subckt_depth += 1,
            ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
            ".control" => control_depth += 1,
            ".endc" => control_depth = control_depth.saturating_sub(1),
            ".sp" if subckt_depth == 0 && control_depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// Parse S-parameter port indices from a vector name `S_<response>_<drive>` (case-insensitive,
/// matching KiCad 17.4 `SMITH_MATH::ParseSParamPorts`).
pub fn parse_sparam_ports(name: &str) -> Option<(u32, u32)> {
    let trimmed = name.trim();
    let rest = trimmed
        .strip_prefix("S_")
        .or_else(|| trimmed.strip_prefix("s_"))?;
    let (resp, drive) = rest.split_once('_')?;
    if drive.contains('_') {
        return None;
    }
    let r = resp.parse::<u32>().ok()?;
    let d = drive.parse::<u32>().ok()?;
    (r > 0 && d > 0).then_some((r, d))
}

/// True when a signal can be plotted on a Smith chart: reflection parameters `S_i_i` and
/// non-S-parameter complex traces pass; transmission parameters `S_i_j` (`i != j`) return false
/// (matching KiCad 17.4 `simulator_frame_ui.cpp:4966-4974`).
pub fn is_smith_reflection_trace(name: &str) -> bool {
    match parse_sparam_ports(name) {
        Some((response, drive)) => response == drive,
        None => true,
    }
}

/// True when `waveforms` contains complex S-parameter traces (`S_<i>_<j>`).
pub fn is_sparam_waveforms(waveforms: &[SpiceWaveform]) -> bool {
    waveforms
        .iter()
        .any(|w| w.is_complex() && parse_sparam_ports(&w.name).is_some())
}

/// Filter out non-reflection transmission traces (`S_i_j`, `i != j`) from a `SpiceRunResult`
/// when Smith chart mode is active (used by CSV export so toolbar-button Smith toggles and
/// `toggle_smith_chart()` always agree).
fn smith_filtered_result<'a>(
    res: &'a SpiceRunResult,
    smith_mode: bool,
) -> std::borrow::Cow<'a, SpiceRunResult> {
    if !smith_mode {
        return std::borrow::Cow::Borrowed(res);
    }
    let mut cloned = res.clone();
    for wf in &mut cloned.waveforms {
        if !is_smith_reflection_trace(&wf.name) {
            wf.visible = false;
        }
    }
    std::borrow::Cow::Owned(cloned)
}

/// Fold top-level SPICE logical cards (merging `+` continuations and skipping `.subckt`/`.control`).
fn fold_top_level_spice_cards(deck: &str) -> Vec<String> {
    let mut logical_cards: Vec<String> = Vec::new();
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    for raw in deck.lines() {
        let trimmed = raw.trim();
        if is_spice_continuation_spacer(trimmed) || trimmed.starts_with(';') {
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix('+') {
            if subckt_depth == 0
                && control_depth == 0
                && let Some(last) = logical_cards.last_mut()
            {
                let clean = strip_spice_inline_comment(rest).trim();
                if !clean.is_empty() {
                    last.push(' ');
                    last.push_str(clean);
                }
            }
            continue;
        }
        if let Some(tok) = first_spice_token(trimmed) {
            match tok.as_str() {
                ".subckt" => {
                    subckt_depth += 1;
                    continue;
                }
                ".ends" => {
                    subckt_depth = subckt_depth.saturating_sub(1);
                    continue;
                }
                ".control" => {
                    control_depth += 1;
                    continue;
                }
                ".endc" => {
                    control_depth = control_depth.saturating_sub(1);
                    continue;
                }
                _ => {}
            }
        }
        if subckt_depth == 0 && control_depth == 0 {
            let clean = strip_spice_inline_comment(trimmed).trim();
            if !clean.is_empty() {
                logical_cards.push(clean.to_string());
            }
        }
    }
    logical_cards
}

/// Evaluate a simple SPICE parameter expression (`+ - * /`, unary `+/-`, parentheses, `{...}`,
/// SPICE suffixes, and `.param` identifiers) to a finite `f64`.
fn eval_spice_param_expr(
    raw: &str,
    params: &std::collections::HashMap<String, f64>,
) -> Option<f64> {
    let mut s = raw.trim();
    loop {
        if s.len() >= 2
            && ((s.starts_with('{') && s.ends_with('}'))
                || (s.starts_with('\'') && s.ends_with('\'')))
        {
            s = s[1..s.len() - 1].trim();
        } else {
            break;
        }
    }
    if s.is_empty() {
        return None;
    }
    let bytes = s.as_bytes();
    let mut pos = 0usize;

    fn skip_ws(b: &[u8], p: &mut usize) {
        while *p < b.len() && b[*p].is_ascii_whitespace() {
            *p += 1;
        }
    }
    fn parse_expr(
        b: &[u8],
        p: &mut usize,
        params: &std::collections::HashMap<String, f64>,
    ) -> Option<f64> {
        let mut lhs = parse_term(b, p, params)?;
        loop {
            skip_ws(b, p);
            if *p >= b.len() {
                break;
            }
            match b[*p] {
                b'+' => {
                    *p += 1;
                    lhs += parse_term(b, p, params)?;
                }
                b'-' => {
                    *p += 1;
                    lhs -= parse_term(b, p, params)?;
                }
                _ => break,
            }
        }
        lhs.is_finite().then_some(lhs)
    }
    fn parse_term(
        b: &[u8],
        p: &mut usize,
        params: &std::collections::HashMap<String, f64>,
    ) -> Option<f64> {
        let mut lhs = parse_unary(b, p, params)?;
        loop {
            skip_ws(b, p);
            if *p >= b.len() {
                break;
            }
            match b[*p] {
                b'*' => {
                    *p += 1;
                    lhs *= parse_unary(b, p, params)?;
                }
                b'/' => {
                    *p += 1;
                    let rhs = parse_unary(b, p, params)?;
                    if rhs == 0.0 {
                        return None;
                    }
                    lhs /= rhs;
                }
                _ => break,
            }
        }
        lhs.is_finite().then_some(lhs)
    }
    fn parse_unary(
        b: &[u8],
        p: &mut usize,
        params: &std::collections::HashMap<String, f64>,
    ) -> Option<f64> {
        skip_ws(b, p);
        if *p >= b.len() {
            return None;
        }
        match b[*p] {
            b'+' => {
                *p += 1;
                parse_unary(b, p, params)
            }
            b'-' => {
                *p += 1;
                Some(-parse_unary(b, p, params)?)
            }
            _ => parse_primary(b, p, params),
        }
    }
    fn parse_primary(
        b: &[u8],
        p: &mut usize,
        params: &std::collections::HashMap<String, f64>,
    ) -> Option<f64> {
        skip_ws(b, p);
        if *p >= b.len() {
            return None;
        }
        if b[*p] == b'(' {
            *p += 1;
            let v = parse_expr(b, p, params)?;
            skip_ws(b, p);
            if *p >= b.len() || b[*p] != b')' {
                return None;
            }
            *p += 1;
            return Some(v);
        }
        let start = *p;
        if b[*p].is_ascii_digit() || b[*p] == b'.' {
            while *p < b.len()
                && (b[*p].is_ascii_alphanumeric() || b[*p] == b'.' || b[*p] == b'_')
            {
                if (*p > start)
                    && (b[*p] == b'e' || b[*p] == b'E')
                    && b.get(*p + 1).is_some_and(|&c| c == b'+' || c == b'-')
                {
                    *p += 2;
                    continue;
                }
                *p += 1;
            }
            let tok = std::str::from_utf8(&b[start..*p]).ok()?;
            return parse_spice_value(tok);
        }
        if b[*p].is_ascii_alphabetic() || b[*p] == b'_' {
            while *p < b.len() && (b[*p].is_ascii_alphanumeric() || b[*p] == b'_') {
                *p += 1;
            }
            let ident = std::str::from_utf8(&b[start..*p]).ok()?.to_ascii_lowercase();
            return params.get(&ident).copied();
        }
        None
    }

    let val = parse_expr(bytes, &mut pos, params)?;
    skip_ws(bytes, &mut pos);
    (pos == bytes.len() && val.is_finite()).then_some(val)
}

/// Extract top-level `.param name = expr` bindings from logical cards:
/// - Splits assignments only at `,` or the next `ident =` assignment so spaced expressions like
///   `.param zz = 25 + 50` or `.param zz = 25 * 3` stay intact.
/// - Keeps only the LAST definition per parameter name (matching ngspice's last-definition-wins
///   semantics for `.param b=30 / a={b*2} / b=40`).
fn parse_spice_params(cards: &[String]) -> std::collections::HashMap<String, f64> {
    let mut last_defs: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for card in cards {
        let mut toks = card.split_whitespace();
        let Some(head) = toks.next() else { continue };
        if !head.eq_ignore_ascii_case(".param") {
            continue;
        }
        let rest = card[head.len()..].trim();
        let bytes = rest.as_bytes();
        let mut i = 0usize;
        let mut card_defs: Vec<(String, String)> = Vec::new();
        while i < bytes.len() {
            while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b',') {
                i += 1;
            }
            let name_start = i;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let name = rest[name_start..i].to_ascii_lowercase();
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if name.is_empty() || i >= bytes.len() || bytes[i] != b'=' {
                break;
            }
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let expr_start = i;
            let mut brace = 0usize;
            let mut paren = 0usize;
            let mut in_sq = false;
            while i < bytes.len() {
                let c = bytes[i];
                if in_sq {
                    if c == b'\'' {
                        in_sq = false;
                    }
                    i += 1;
                    continue;
                }
                match c {
                    b'\'' => in_sq = true,
                    b'{' => brace += 1,
                    b'}' => brace = brace.saturating_sub(1),
                    b'(' => paren += 1,
                    b')' => paren = paren.saturating_sub(1),
                    b',' if brace == 0 && paren == 0 => break,
                    b' ' | b'\t' if brace == 0 && paren == 0 => {
                        // Look ahead: break only if another `ident =` assignment starts here.
                        let mut j = i;
                        while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                            j += 1;
                        }
                        if j < bytes.len() && (bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
                            let mut k = j;
                            while k < bytes.len()
                                && (bytes[k].is_ascii_alphanumeric() || bytes[k] == b'_')
                            {
                                k += 1;
                            }
                            while k < bytes.len() && bytes[k].is_ascii_whitespace() {
                                k += 1;
                            }
                            if k < bytes.len() && bytes[k] == b'=' {
                                break;
                            }
                        }
                    }
                    _ => {}
                }
                i += 1;
            }
            let expr = rest[expr_start..i].trim();
            if !expr.is_empty() {
                card_defs.push((name, expr.to_string()));
            }
        }
        let multi = card_defs.len() > 1;
        for (name, expr) in card_defs {
            let unbraced_spaced = multi
                && !((expr.starts_with('{') && expr.ends_with('}'))
                    || (expr.starts_with('\'') && expr.ends_with('\'')))
                && expr.bytes().any(|b| b.is_ascii_whitespace());
            if unbraced_spaced {
                // On a multi-assignment `.param` card, ngspice splits unbraced spaced arithmetic
                // unpredictably; mark unresolved instead of guessing.
                last_defs.insert(name, String::new());
            } else {
                last_defs.insert(name, expr);
            }
        }
    }
    let mut resolved = std::collections::HashMap::new();
    for _ in 0..8 {
        let mut progressed = false;
        for (name, expr) in &last_defs {
            if let Some(v) = eval_spice_param_expr(expr, &resolved)
                && resolved.insert(name.clone(), v) != Some(v)
            {
                progressed = true;
            }
        }
        if !progressed {
            break;
        }
    }
    resolved
}

/// Extract per-port reference impedances `portnum -> Option<z0>` (ohms) from top-level port sources
/// in an ngspice `.sp` deck, folding `+` continuations, supporting spaces around `=` and `{expr}`
/// `.param` expressions (`z0 {zz}`, `z0 {2*zz}`), defaulting omitted `z0` to `Some(50.0)`, and
/// returning `None` for an explicitly specified `z0` expression that cannot be statically resolved
/// (never silently guessing `50 Ω` for a parameterized port).
pub fn parse_smith_port_impedances_opt(deck: &str) -> std::collections::HashMap<u32, Option<f64>> {
    let cards = fold_top_level_spice_cards(deck);
    let params = parse_spice_params(&cards);
    let mut out = std::collections::HashMap::new();

    for card in &cards {
        let mut flat: Vec<String> = Vec::new();
        let bytes = card.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i >= bytes.len() {
                break;
            }
            if bytes[i] == b'=' {
                i += 1;
                continue;
            }
            let start = i;
            let mut brace = 0usize;
            let mut paren = 0usize;
            let mut in_sq = false;
            while i < bytes.len() {
                let c = bytes[i];
                if in_sq {
                    if c == b'\'' {
                        in_sq = false;
                    }
                    i += 1;
                    continue;
                }
                match c {
                    b'\'' => in_sq = true,
                    b'{' => brace += 1,
                    b'}' => brace = brace.saturating_sub(1),
                    b'(' => paren += 1,
                    b')' => paren = paren.saturating_sub(1),
                    b' ' | b'\t' if brace == 0 && paren == 0 => break,
                    b'=' if brace == 0 && paren == 0 => break,
                    _ => {}
                }
                i += 1;
            }
            let tok = card[start..i].trim();
            if !tok.is_empty() {
                flat.push(tok.to_string());
            }
        }
        let mut port_num: Option<u32> = None;
        let mut saw_z0 = false;
        let mut port_z0: Option<f64> = None;
        for (idx, tok) in flat.iter().enumerate() {
            if tok.eq_ignore_ascii_case("portnum")
                && let Some(next) = flat.get(idx + 1)
            {
                port_num = next.parse::<u32>().ok().filter(|&p| p > 0);
            } else if tok.eq_ignore_ascii_case("z0")
                && let Some(next) = flat.get(idx + 1)
            {
                saw_z0 = true;
                port_z0 = eval_spice_param_expr(next, &params).filter(|z| z.is_finite() && *z > 0.0);
            }
        }
        if let Some(p) = port_num {
            out.insert(p, if saw_z0 { port_z0 } else { Some(50.0) });
        }
    }
    out
}

/// Extract resolved per-port reference impedances `portnum -> z0` (ohms) from top-level port
/// sources in an ngspice `.sp` deck (omitting ports whose parameterized `z0` could not be resolved).
pub fn parse_smith_port_impedances(deck: &str) -> std::collections::HashMap<u32, f64> {
    parse_smith_port_impedances_opt(deck)
        .into_iter()
        .filter_map(|(p, z)| z.map(|v| (p, v)))
        .collect()
}

/// Resolve the reference impedance `Z0` (ohms) for a specific Smith trace (`S_<port>_<port>`):
/// returns `None` when the port explicitly declared an unresolvable parameterized `z0`, `Some(z0)`
/// when resolved, or `Some(default_z0)` for ports not listed in `port_z0s`.
pub fn smith_z0_for_trace_opt(
    name: &str,
    port_z0s: &std::collections::HashMap<u32, Option<f64>>,
    default_z0: f64,
) -> Option<f64> {
    if let Some((resp, _)) = parse_sparam_ports(name)
        && let Some(&entry) = port_z0s.get(&resp)
    {
        return entry.filter(|z| z.is_finite() && *z > 0.0);
    }
    Some(if default_z0.is_finite() && default_z0 > 0.0 {
        default_z0
    } else {
        50.0
    })
}

/// Resolve the reference impedance `Z0` (ohms) for a specific Smith trace (`S_<port>_<port>`),
/// using its port's `z0` from `port_z0s` when present and falling back to `default_z0` (`50.0` Ω).
pub fn smith_z0_for_trace(
    name: &str,
    port_z0s: &std::collections::HashMap<u32, f64>,
    default_z0: f64,
) -> f64 {
    if let Some((resp, _)) = parse_sparam_ports(name)
        && let Some(&z0) = port_z0s.get(&resp)
        && z0.is_finite()
        && z0 > 0.0
    {
        return z0;
    }
    if default_z0.is_finite() && default_z0 > 0.0 {
        default_z0
    } else {
        50.0
    }
}

/// Default fallback reference impedance `Z0` (ohms) for Smith traces whose port is not explicitly
/// declared in the deck (KiCad / ngspice standard `50.0` Ω; per-port values come from
/// `parse_smith_port_impedances`).
pub fn parse_smith_reference_impedance(_deck: &str) -> f64 {
    50.0
}

/// Convert polar `(mag, phase_deg)` to rectangular reflection coefficient `(Re(Γ), Im(Γ))`.
pub fn polar_to_gamma(mag: f64, phase_deg: f64) -> (f64, f64) {
    let rad = phase_deg.to_radians();
    (mag * rad.cos(), mag * rad.sin())
}

/// Impedance of a reflection coefficient `Z = Z0 * (1 + Γ) / (1 - Γ)` (KiCad `SMITH_MATH::GammaToImpedance`).
/// Returns `None` at the `Γ = 1` open-circuit singularity.
pub fn gamma_to_impedance(re: f64, im: f64, z0: f64) -> Option<(f64, f64)> {
    let denom = (1.0 - re) * (1.0 - re) + im * im;
    if !denom.is_finite() || denom < 1e-12 {
        return None;
    }
    let r = (1.0 - re * re - im * im) / denom * z0;
    let x = 2.0 * im / denom * z0;
    (r.is_finite() && x.is_finite()).then_some((r, x))
}

/// Voltage Standing Wave Ratio `(1 + |Γ|) / (1 - |Γ|)` (KiCad `SMITH_MATH::VSWR`).
pub fn smith_vswr(gamma_mag: f64) -> f64 {
    if !gamma_mag.is_finite() || gamma_mag >= 1.0 {
        f64::INFINITY
    } else if gamma_mag <= 0.0 {
        1.0
    } else {
        (1.0 + gamma_mag) / (1.0 - gamma_mag)
    }
}

/// Return Loss `-20 * log10(|Γ|)` in dB (KiCad `SMITH_MATH::ReturnLoss`).
pub fn smith_return_loss_db(gamma_mag: f64) -> f64 {
    if !gamma_mag.is_finite() || gamma_mag <= 0.0 {
        f64::INFINITY
    } else {
        -20.0 * gamma_mag.log10()
    }
}

/// Series equivalent inductance `L = X / (2πf)` in henries for inductive reactance `X > 0`.
pub fn smith_series_inductance(reactance: f64, freq_hz: f64) -> Option<f64> {
    if reactance > 0.0 && freq_hz > 0.0 && reactance.is_finite() && freq_hz.is_finite() {
        Some(reactance / (2.0 * std::f64::consts::PI * freq_hz))
    } else {
        None
    }
}

/// Series equivalent capacitance `C = 1 / (2πf * (-X))` in farads for capacitive reactance `X < 0`.
pub fn smith_series_capacitance(reactance: f64, freq_hz: f64) -> Option<f64> {
    if reactance < 0.0 && freq_hz > 0.0 && reactance.is_finite() && freq_hz.is_finite() {
        Some(1.0 / (2.0 * std::f64::consts::PI * freq_hz * -reactance))
    } else {
        None
    }
}

/// Smith chart placement + pan/zoom mapping `Γ <-> screen` (KiCad `SMITH_VIEW`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SmithView {
    pub center_x: f64,
    pub center_y: f64,
    pub radius: f64,
    pub zoom: f64,
    pub pan_x: f64,
    pub pan_y: f64,
}

impl SmithView {
    pub fn fit(x: f64, y: f64, w: f64, h: f64, zoom: f64, pan_x: f64, pan_y: f64) -> Self {
        let base_r = (w.min(h) * 0.5 - 12.0).max(16.0);
        let z = if zoom.is_finite() {
            zoom.clamp(1.0, 50.0)
        } else {
            1.0
        };
        let (px, py) = if z <= 1.0 + 1e-6 {
            (0.0, 0.0)
        } else {
            (
                if pan_x.is_finite() { pan_x } else { 0.0 },
                if pan_y.is_finite() { pan_y } else { 0.0 },
            )
        };
        Self {
            center_x: x + w * 0.5,
            center_y: y + h * 0.5,
            radius: base_r * z,
            zoom: z,
            pan_x: px,
            pan_y: py,
        }
    }

    pub fn to_screen(&self, re: f64, im: f64) -> (f64, f64) {
        const LIMIT: f64 = 1e7;
        let dx = (re - self.pan_x) * self.radius;
        let dy = (im - self.pan_y) * self.radius;
        let cx = if dx.is_finite() { dx.clamp(-LIMIT, LIMIT) } else { 0.0 };
        let cy = if dy.is_finite() { dy.clamp(-LIMIT, LIMIT) } else { 0.0 };
        (self.center_x + cx, self.center_y - cy)
    }

    pub fn to_gamma(&self, sx: f64, sy: f64) -> (f64, f64) {
        (
            self.pan_x + (sx - self.center_x) / self.radius,
            self.pan_y - (sy - self.center_y) / self.radius,
        )
    }

    /// Pan that keeps the `Γ` point under `(sx, sy)` fixed when zooming to `new_zoom`
    /// (KiCad `SMITH_MATH::ZoomAboutPoint`), recentering to `(0, 0)` at `zoom == 1.0`.
    pub fn zoom_about_point(&self, sx: f64, sy: f64, new_zoom: f64) -> (f64, f64) {
        let nz = new_zoom.clamp(1.0, 50.0);
        if nz <= 1.0 + 1e-6 {
            return (0.0, 0.0);
        }
        let (gx, gy) = self.to_gamma(sx, sy);
        let new_r = self.radius / self.zoom * nz;
        (
            gx - (sx - self.center_x) / new_r,
            gy + (sy - self.center_y) / new_r,
        )
    }
}

/// Sample a constant-resistance circle `r >= 0` in the Γ plane: center `(r/(r+1), 0)`, radius `1/(r+1)`.
fn smith_resistance_circle_points(r: f64, steps: usize) -> Vec<(f64, f64)> {
    let cx = r / (r + 1.0);
    let rad = 1.0 / (r + 1.0);
    (0..=steps)
        .map(|i| {
            let a = (i as f64 / steps as f64) * std::f64::consts::TAU;
            (cx + rad * a.cos(), rad * a.sin())
        })
        .collect()
}

/// Sample a constant-reactance arc `x != 0` inside the unit circle `|Γ| <= 1`:
/// circle center `(1, 1/x)`, radius `1/|x|`, from `(1, 0)` to `((x^2-1)/(x^2+1), 2x/(x^2+1))`.
fn smith_reactance_arc_points(x: f64, steps: usize) -> Vec<(f64, f64)> {
    let cy = 1.0 / x;
    let rad = cy.abs();
    let a0 = (-cy).atan2(0.0); // angle at (1, 0): -pi/2 for x > 0, +pi/2 for x < 0
    let ix = (x * x - 1.0) / (x * x + 1.0);
    let iy = 2.0 * x / (x * x + 1.0);
    let mut a1 = (iy - cy).atan2(ix - 1.0);
    // Walk the shorter arc inside the unit circle (toward Re < 1).
    let mut delta = a1 - a0;
    while delta > std::f64::consts::PI {
        delta -= std::f64::consts::TAU;
    }
    while delta < -std::f64::consts::PI {
        delta += std::f64::consts::TAU;
    }
    a1 = a0 + delta;
    (0..=steps)
        .map(|i| {
            let t = i as f64 / steps as f64;
            let a = a0 + t * (a1 - a0);
            (1.0 + rad * a.cos(), cy + rad * a.sin())
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct SmithCursorSignal {
    pub name: String,
    pub color: u32,
    /// Resolved port `Z0` (ohms), or `None` when the port's `z0` expression could not be resolved.
    pub z0: Option<f64>,
    pub mag: f64,
    pub phase_deg: f64,
    pub re: f64,
    pub im: f64,
    pub impedance: Option<(f64, f64)>,
    pub vswr: f64,
    pub return_loss_db: f64,
    pub series_l: Option<f64>,
    pub series_c: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SmithCursorReadout {
    pub freq_hz: f64,
    pub z0: f64,
    pub signals: Vec<SmithCursorSignal>,
}

/// Sample every visible reflection trace at normalized frequency position `frac` in `[0, 1]`
/// (using log-frequency interpolation when `f_min > 0`), resolving each trace's port `Z0` from
/// `port_z0s` (`None` keeps impedance unknown rather than guessing `50 Ω`).
pub fn compute_smith_cursor_readout_opt(
    waveforms: &[SpiceWaveform],
    frac: f64,
    port_z0s: &std::collections::HashMap<u32, Option<f64>>,
    default_z0: f64,
) -> Option<SmithCursorReadout> {
    let vis: Vec<&SpiceWaveform> = waveforms
        .iter()
        .filter(|w| w.visible && w.is_complex() && !w.x.is_empty() && is_smith_reflection_trace(&w.name))
        .collect();
    if vis.is_empty() {
        return None;
    }
    let mut min_f = f64::INFINITY;
    let mut max_f = f64::NEG_INFINITY;
    for w in &vis {
        for &f in &w.x {
            if f.is_finite() {
                min_f = min_f.min(f);
                max_f = max_f.max(f);
            }
        }
    }
    if !min_f.is_finite() || !max_f.is_finite() {
        return None;
    }
    let f_clamped = frac.clamp(0.0, 1.0);
    let freq_hz = if min_f > 0.0 && max_f > min_f {
        10.0_f64.powf(min_f.log10() + f_clamped * (max_f.log10() - min_f.log10()))
    } else {
        min_f + f_clamped * (max_f - min_f)
    };
    let mut signals = Vec::with_capacity(vis.len());
    for w in vis {
        let mag = sample_linear_at(&w.x, &w.y, freq_hz)?;
        let phase_deg = sample_bode_phase_at(&w.x, &w.phase_deg, freq_hz)?;
        let (re, im) = polar_to_gamma(mag, phase_deg);
        let z0 = smith_z0_for_trace_opt(&w.name, port_z0s, default_z0);
        let impedance = z0.and_then(|z| gamma_to_impedance(re, im, z));
        let (series_l, series_c) = match (z0, impedance) {
            (Some(z), Some((_, x))) if x.abs() >= 1e-6 * z.max(1.0) => (
                smith_series_inductance(x, freq_hz),
                smith_series_capacitance(x, freq_hz),
            ),
            _ => (None, None),
        };
        signals.push(SmithCursorSignal {
            name: w.name.clone(),
            color: w.color,
            z0,
            mag,
            phase_deg,
            re,
            im,
            impedance,
            vswr: smith_vswr(mag),
            return_loss_db: smith_return_loss_db(mag),
            series_l,
            series_c,
        });
    }
    Some(SmithCursorReadout { freq_hz, z0: default_z0, signals })
}

/// Sample every visible reflection trace at normalized frequency position `frac` in `[0, 1]`.
pub fn compute_smith_cursor_readout(
    waveforms: &[SpiceWaveform],
    frac: f64,
    port_z0s: &std::collections::HashMap<u32, f64>,
    default_z0: f64,
) -> Option<SmithCursorReadout> {
    let opt: std::collections::HashMap<u32, Option<f64>> =
        port_z0s.iter().map(|(&k, &v)| (k, Some(v))).collect();
    compute_smith_cursor_readout_opt(waveforms, frac, &opt, default_z0)
}

fn sample_linear_at(x: &[f64], y: &[f64], target_x: f64) -> Option<f64> {
    if x.is_empty() || y.len() != x.len() {
        return None;
    }
    if target_x <= x[0] {
        return Some(y[0]);
    }
    let last = x.len() - 1;
    if target_x >= x[last] {
        return Some(y[last]);
    }
    let idx = x.partition_point(|&v| v < target_x);
    if idx == 0 {
        return Some(y[0]);
    }
    let x0 = x[idx - 1];
    let x1 = x[idx];
    let span = x1 - x0;
    let t = if span.abs() > 1e-30 {
        ((target_x - x0) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    Some(y[idx - 1] + t * (y[idx] - y[idx - 1]))
}

/// Format one Smith chart cursor signal line (`|Γ|`, `∠Γ`, `Z = R ± jX`, `VSWR`, `RL`, `L`/`C`).
pub fn format_smith_cursor_signal(sig: &SmithCursorSignal) -> String {
    let clean_2dp = |v: f64| if v.abs() < 0.005 { 0.0 } else { v };
    let clean_1dp = |v: f64| if v.abs() < 0.05 { 0.0 } else { v };
    let z_str = match (sig.z0, sig.impedance) {
        (None, _) => "? (Z0 unresolved)".to_string(),
        (Some(z0), Some((r, x))) => {
            let r = clean_2dp(r);
            let x = clean_2dp(x);
            let sign = if x < 0.0 { "-" } else { "+" };
            format!("{:.2} {sign} j{:.2} Ω (Z0={}Ω)", r, x.abs(), fmt_eng(z0))
        }
        (Some(_), None) => "∞ (open)".to_string(),
    };
    let vswr_str = if sig.vswr.is_finite() {
        format!("{:.2}", sig.vswr)
    } else {
        "∞".to_string()
    };
    let rl_str = if sig.return_loss_db.is_finite() {
        format!("{:.2} dB", clean_2dp(sig.return_loss_db))
    } else {
        "∞ dB".to_string()
    };
    let react_str = if let Some(l) = sig.series_l {
        format!("  |  L {}", fmt_eng(l)) + "H"
    } else if let Some(c) = sig.series_c {
        format!("  |  C {}", fmt_eng(c)) + "F"
    } else {
        String::new()
    };
    format!(
        "{}: |Γ| {:.3} ∠ {:.1}°  |  Z {z_str}  |  VSWR {vswr_str}  |  RL {rl_str}{react_str}",
        sig.name,
        sig.mag,
        clean_1dp(sig.phase_deg)
    )
}

/// Render a Smith chart PNG for visible reflection S-parameter waveforms.
#[allow(clippy::too_many_arguments)]
pub fn render_smith_plot_png(
    waveforms: &[SpiceWaveform],
    port_z0s: &std::collections::HashMap<u32, f64>,
    default_z0: f64,
    show_legend: bool,
    dark_mode: bool,
    zoom: f64,
    pan: (f64, f64),
    cursors: Option<(f64, f64)>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    let opt: std::collections::HashMap<u32, Option<f64>> =
        port_z0s.iter().map(|(&k, &v)| (k, Some(v))).collect();
    render_smith_plot_png_opt(
        waveforms,
        &opt,
        default_z0,
        show_legend,
        dark_mode,
        zoom,
        pan,
        cursors,
        width,
        height,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_smith_plot_png_opt(
    waveforms: &[SpiceWaveform],
    port_z0s: &std::collections::HashMap<u32, Option<f64>>,
    default_z0: f64,
    show_legend: bool,
    dark_mode: bool,
    zoom: f64,
    pan: (f64, f64),
    cursors: Option<(f64, f64)>,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    if width < 160 || height < 120 {
        return Err("PNG plot dimensions must be at least 160x120.".into());
    }
    let vis: Vec<&SpiceWaveform> = waveforms
        .iter()
        .filter(|w| w.visible && w.is_complex() && !w.x.is_empty() && is_smith_reflection_trace(&w.name))
        .collect();
    if vis.is_empty() {
        return Err("No visible reflection S-parameter waveforms to export as Smith chart PNG.".into());
    }

    let bg = if dark_mode {
        rgba_from_hex(0x14171C, 255)
    } else {
        rgba_from_hex(0xFFFFFF, 255)
    };
    let grid = if dark_mode {
        rgba_from_hex(0x2F3744, 255)
    } else {
        rgba_from_hex(0xD0D4DC, 255)
    };
    let axis_col = if dark_mode {
        rgba_from_hex(0x4B5565, 255)
    } else {
        rgba_from_hex(0x9AA3B2, 255)
    };
    let fg = if dark_mode {
        rgba_from_hex(0xE6EAF0, 255)
    } else {
        rgba_from_hex(0x1E232A, 255)
    };

    let mut img = image::RgbaImage::from_pixel(width, height, image::Rgba(bg));
    let pad = 20.0;
    let clip = (
        pad as i32,
        pad as i32,
        (width as f64 - pad) as i32,
        (height as f64 - pad) as i32,
    );
    let full_clip = (0i32, 0i32, width as i32 - 1, height as i32 - 1);
    let view = SmithView::fit(pad, pad, width as f64 - 2.0 * pad, height as f64 - 2.0 * pad, zoom, pan.0, pan.1);

    // Constant-resistance circles (r = 0 is the outer unit circle).
    for &r in &[0.0, 0.2, 0.5, 1.0, 2.0, 5.0] {
        let pts = smith_resistance_circle_points(r, 96);
        let col = if r == 0.0 { axis_col } else { grid };
        for pair in pts.windows(2) {
            let (x0, y0) = view.to_screen(pair[0].0, pair[0].1);
            let (x1, y1) = view.to_screen(pair[1].0, pair[1].1);
            draw_line_clipped(&mut img, x0, y0, x1, y1, clip, col, false);
        }
    }
    // Constant-reactance arcs clipped to unit circle.
    for &x in &[-5.0, -2.0, -1.0, -0.5, -0.2, 0.2, 0.5, 1.0, 2.0, 5.0] {
        let pts = smith_reactance_arc_points(x, 48);
        for pair in pts.windows(2) {
            let (x0, y0) = view.to_screen(pair[0].0, pair[0].1);
            let (x1, y1) = view.to_screen(pair[1].0, pair[1].1);
            draw_line_clipped(&mut img, x0, y0, x1, y1, clip, grid, false);
        }
    }
    // Real axis (-1, 0) -> (1, 0).
    let (ax0, ay0) = view.to_screen(-1.0, 0.0);
    let (ax1, ay1) = view.to_screen(1.0, 0.0);
    draw_line_clipped(&mut img, ax0, ay0, ax1, ay1, clip, axis_col, false);

    // Reflection traces.
    let thick = height >= 360;
    for wf in &vis {
        let col = rgba_from_hex(wf.color, 255);
        for idx in 1..wf.x.len() {
            let (re0, im0) = polar_to_gamma(wf.y[idx - 1], wf.phase_deg[idx - 1]);
            let (re1, im1) = polar_to_gamma(wf.y[idx], wf.phase_deg[idx]);
            let (sx0, sy0) = view.to_screen(re0, im0);
            let (sx1, sy1) = view.to_screen(re1, im1);
            draw_line_clipped(&mut img, sx0, sy0, sx1, sy1, clip, col, thick);
        }
    }

    // Optional C1 / C2 frequency cursor markers.
    if let Some((c1_frac, c2_frac)) = cursors {
        for (frac, hex) in [(c1_frac, 0x3B82F6), (c2_frac, 0xF59E0B)] {
            if let Some(ro) = compute_smith_cursor_readout_opt(waveforms, frac, port_z0s, default_z0) {
                let col = rgba_from_hex(hex, 255);
                for sig in &ro.signals {
                    let (sx, sy) = view.to_screen(sig.re, sig.im);
                    draw_line_clipped(&mut img, sx - 5.0, sy, sx + 5.0, sy, clip, col, thick);
                    draw_line_clipped(&mut img, sx, sy - 5.0, sx, sy + 5.0, clip, col, thick);
                }
            }
        }
    }

    let label_h = (height as f64 / 52.0).clamp(8.0, 12.0);
    let title = format!("Smith Chart (Z0 = {} Ω)", fmt_eng(default_z0));
    draw_png_text(&mut img, &title, 10.0, 10.0, label_h, full_clip, fg);

    if show_legend {
        let mut ly = 28.0;
        for wf in &vis {
            let col = rgba_from_hex(wf.color, 255);
            draw_line_clipped(&mut img, 10.0, ly + 4.0, 24.0, ly + 4.0, full_clip, col, true);
            draw_png_text(&mut img, &wf.name, 28.0, ly, label_h * 0.9, full_clip, fg);
            ly += label_h + 6.0;
        }
    }

    let mut out = Vec::new();
    let encoder = image::codecs::png::PngEncoder::new(&mut out);
    image::ImageEncoder::write_image(
        encoder,
        img.as_raw(),
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(|e| format!("Failed encoding Smith chart PNG: {e}"))?;
    Ok(out)
}

fn spice_analysis_from_line(line: &str) -> Option<SpiceAnalysis> {
    match first_spice_token(line)?.as_str() {
        ".tran" => Some(SpiceAnalysis::Transient),
        ".ac" | ".sp" => Some(SpiceAnalysis::AcSweep),
        ".dc" => Some(SpiceAnalysis::DcSweep),
        other if is_other_analysis_token(other) => analyses::Kind::from_token(other).map(SpiceAnalysis::Batch),
        ".op" => Some(SpiceAnalysis::OperatingPoint),
        _ => None,
    }
}

fn spice_analysis_from_command(cmd: &str) -> Option<SpiceAnalysis> {
    cmd.lines().find_map(spice_analysis_from_line)
}

fn is_spice_analysis_directive(cmd: &str) -> bool {
    spice_analysis_from_command(cmd).is_some()
}

fn is_registered_user_signal(sig: &str, user_defined_signals: &[String]) -> bool {
    let s = sig.trim();
    let s_compact: String = s.split_whitespace().collect();
    user_defined_signals.iter().any(|u| {
        let ut = u.trim();
        ut.eq_ignore_ascii_case(s)
            || ut
                .split_whitespace()
                .collect::<String>()
                .eq_ignore_ascii_case(&s_compact)
    })
}

fn probe_matches_signal(probe: &str, sig: &str, user_defined_signals: &[String]) -> bool {
    let p = probe.trim();
    let s = sig.trim();
    if p.eq_ignore_ascii_case(s) {
        return true;
    }
    let p_compact: String = p.split_whitespace().collect();
    let s_compact: String = s.split_whitespace().collect();
    if p_compact.eq_ignore_ascii_case(&s_compact) {
        return true;
    }
    let p_unq = unquote_hierarchical_v_args(&p_compact);
    let s_unq = unquote_hierarchical_v_args(&s_compact);
    if p_unq.eq_ignore_ascii_case(&s_unq) {
        return true;
    }
    // Never treat a registered user-defined expression (e.g. `out-1` = `out - 1`)
    // as a bare node name equivalent to `V(out-1)`.
    let p_is_user = is_registered_user_signal(p, user_defined_signals);
    let s_is_user = is_registered_user_signal(s, user_defined_signals);
    if !p_is_user && !p.contains('(') && !p.starts_with('@') {
        format!("V({p})").eq_ignore_ascii_case(s)
            || format!("V({p_compact})").eq_ignore_ascii_case(&s_compact)
    } else if !s_is_user && !s.contains('(') && !s.starts_with('@') {
        format!("V({s})").eq_ignore_ascii_case(p)
            || format!("V({s_compact})").eq_ignore_ascii_case(&p_compact)
    } else {
        false
    }
}

fn toggle_node_probe_in_list(
    custom_probes: &mut Vec<String>,
    seed_active: &[String],
    node_name: &str,
    user_defined_signals: &[String],
) {
    if custom_probes.is_empty() {
        *custom_probes = seed_active.to_vec();
    }
    let node_probe = format!("v({node_name})");
    if let Some(pos) = custom_probes
        .iter()
        .position(|n| probe_matches_signal(n, &node_probe, user_defined_signals))
    {
        if custom_probes.len() > 1 {
            custom_probes.remove(pos);
        }
    } else {
        custom_probes.push(node_probe);
    }
}

fn toggle_user_probe_in_list(
    custom_probes: &mut Vec<String>,
    seed_active: &[String],
    expr_name: &str,
    user_defined_signals: &[String],
) {
    if custom_probes.is_empty() {
        *custom_probes = seed_active.to_vec();
    }
    if let Some(pos) = custom_probes
        .iter()
        .position(|n| probe_matches_signal(n, expr_name, user_defined_signals))
    {
        if custom_probes.len() > 1 {
            custom_probes.remove(pos);
        }
    } else {
        custom_probes.push(expr_name.to_string());
    }
}

/// Write a KiCad `.wbk` workbook JSON string to `path` (appending `.wbk` if missing):
/// - If `expected_original` is `Some(orig)`, verifies the file hasn't changed on disk since Open
///   and preserves permissions/symlinks via `crate::engine::replace_unchanged`.
/// - If `expected_original` is `None` and `allow_overwrite` is `false` (Save Workbook to a
///   default `<stem>.wbk` that was never opened), uses `persist_noclobber` so an existing
///   unopened workbook is never silently overwritten.
/// - If `allow_overwrite` is `true` (explicit Save As confirmation), overwrites existing files
///   via `replace_unchanged` (preserving mode/symlink).
pub fn write_spice_workbook(
    path: &Path,
    json: &str,
    expected_original: Option<&[u8]>,
    allow_overwrite: bool,
) -> Result<PathBuf, String> {
    let target = if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("wbk"))
    {
        path.to_path_buf()
    } else {
        let mut os = path.as_os_str().to_os_string();
        os.push(".wbk");
        PathBuf::from(os)
    };
    if let Some(orig) = expected_original {
        crate::engine::replace_unchanged(&target, orig, json.as_bytes()).map_err(|e| {
            let msg = e.to_string();
            if msg.contains("Reopen the table") || msg.contains("changed on disk") {
                format!(
                    "{} changed on disk since it was opened; reopen or use Save Workbook As.",
                    target.display()
                )
            } else {
                format!("Cannot save {}: {msg}", target.display())
            }
        })?;
        return Ok(target);
    }
    if target.exists() {
        if !allow_overwrite {
            return Err(format!(
                "{} already exists and was not opened in this session; open it first or use Save Workbook As.",
                target.display()
            ));
        }
        let orig = std::fs::read(&target)
            .map_err(|e| format!("Cannot read {}: {e}", target.display()))?;
        crate::engine::replace_unchanged(&target, &orig, json.as_bytes())
            .map_err(|e| format!("Cannot save {}: {e}", target.display()))?;
        return Ok(target);
    }
    let parent = target
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Cannot create directory {}: {e}", parent.display()))?;
    let mut tmp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| format!("Cannot create temp file in {}: {e}", parent.display()))?;
    tmp.write_all(json.as_bytes())
        .map_err(|e| format!("Cannot write {}: {e}", target.display()))?;
    tmp.as_file()
        .sync_all()
        .map_err(|e| format!("Cannot sync {}: {e}", target.display()))?;
    tmp.persist_noclobber(&target).map_err(|e| {
        if e.error.kind() == std::io::ErrorKind::AlreadyExists {
            format!(
                "{} already exists; open it first or use Save Workbook As.",
                target.display()
            )
        } else {
            format!("Cannot save {}: {}", target.display(), e.error)
        }
    })?;
    Ok(target)
}

fn find_analysis_command_in_deck(deck: &str, analysis: SpiceAnalysis) -> Option<String> {
    let lines: Vec<&str> = deck.lines().collect();
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    for (idx, &line) in lines.iter().enumerate() {
        if let Some(tok) = first_spice_token(line) {
            match tok.as_str() {
                ".subckt" => {
                    subckt_depth += 1;
                    continue;
                }
                ".ends" => {
                    subckt_depth = subckt_depth.saturating_sub(1);
                    continue;
                }
                ".control" => {
                    control_depth += 1;
                    continue;
                }
                ".endc" => {
                    control_depth = control_depth.saturating_sub(1);
                    continue;
                }
                _ => {}
            }
        }
        if subckt_depth == 0
            && control_depth == 0
            && spice_analysis_from_line(line) == Some(analysis)
        {
            let mut parts = vec![line.trim().to_string()];
            for &next in &lines[idx + 1..] {
                let t = next.trim();
                if t.starts_with('+') {
                    parts.push(t.to_string());
                } else if is_spice_continuation_spacer(t) {
                    continue;
                } else {
                    break;
                }
            }
            return Some(parts.join("\n"));
        }
    }
    None
}

fn extract_active_analysis_command(deck: &str, analysis: SpiceAnalysis) -> String {
    find_analysis_command_in_deck(deck, analysis).unwrap_or_else(|| match analysis {
        SpiceAnalysis::Transient => ".tran 1u 10m".to_string(),
        SpiceAnalysis::AcSweep => ".ac dec 20 1 1Meg".to_string(),
        SpiceAnalysis::DcSweep => ".dc V1 0 5 0.1".to_string(),
        SpiceAnalysis::OperatingPoint => ".op".to_string(),
        SpiceAnalysis::Batch(kind) => kind.example().into(),
    })
}

fn parse_workbook_analysis(commands: &[String], raw: Option<&str>) -> Option<SpiceAnalysis> {
    for cmd in commands {
        if let Some(a) = spice_analysis_from_command(cmd) {
            return Some(a);
        }
    }
    if let Some(a) = raw.map(|s| s.trim().to_ascii_uppercase()) {
        match a.as_str() {
            "TRAN" | "TRANSIENT" => return Some(SpiceAnalysis::Transient),
            "AC" | "SP" => return Some(SpiceAnalysis::AcSweep),
            "DC" => return Some(SpiceAnalysis::DcSweep),
            "OP" => return Some(SpiceAnalysis::OperatingPoint),
            other => return analyses::Kind::from_token(&format!(".{}", other.to_ascii_lowercase())).map(SpiceAnalysis::Batch),
        }
    }
    None
}

pub(crate) fn replace_analysis_directive_in_deck(deck: &str, new_cmd: &str) -> String {
    let cmd_lines: Vec<String> = new_cmd
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect();
    if cmd_lines.is_empty() {
        return deck.to_string();
    }
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    let mut replaced = false;
    let mut skip_cont = false;
    let mut out = Vec::new();
    for line in deck.lines() {
        let trimmed = line.trim();
        if skip_cont {
            if trimmed.starts_with('+') {
                continue;
            }
            if is_spice_continuation_spacer(trimmed) {
                out.push(line.to_string());
                continue;
            }
            skip_cont = false;
        }
        if let Some(tok) = first_spice_token(line) {
            match tok.as_str() {
                ".subckt" => subckt_depth += 1,
                ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
                ".control" => control_depth += 1,
                ".endc" => control_depth = control_depth.saturating_sub(1),
                _ => {}
            }
        }
        if subckt_depth == 0
            && control_depth == 0
            && (spice_analysis_from_line(line).is_some()
                || first_spice_token(line)
                    .as_deref()
                    .is_some_and(is_other_analysis_token))
        {
            if !replaced {
                out.extend(cmd_lines.iter().cloned());
                replaced = true;
            }
            skip_cont = true;
        } else {
            out.push(line.to_string());
        }
    }
    if !replaced {
        let insert_at = out
            .iter()
            .rposition(|l| first_spice_token(l).as_deref() == Some(".end"))
            .unwrap_or(out.len());
        for (i, l) in cmd_lines.into_iter().enumerate() {
            out.insert(insert_at + i, l);
        }
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

fn inject_extra_spice_directives(deck: &str, extras: &[String]) -> String {
    let mut out: Vec<String> = deck.lines().map(str::to_string).collect();
    let mut to_insert: Vec<String> = Vec::new();
    for extra in extras {
        let trimmed = extra.trim();
        if trimmed.is_empty() {
            continue;
        }
        let already = out.iter().any(|l| l.trim().eq_ignore_ascii_case(trimmed));
        if !already {
            to_insert.push(trimmed.to_string());
        }
    }
    if to_insert.is_empty() {
        return deck.to_string();
    }
    let insert_at = out
        .iter()
        .rposition(|l| first_spice_token(l).as_deref() == Some(".end"))
        .unwrap_or(out.len());
    for (i, line) in to_insert.into_iter().enumerate() {
        out.insert(insert_at + i, line);
    }
    let mut joined = out.join("\n");
    joined.push('\n');
    joined
}

/// Encode PNG bytes as a KiCad schematic `(image (at 0 0) (uuid ...) (data ...))` S-expression
/// matching `SIMULATOR_CONTROL::ExportPlotToSchematic` (`simulator_control.cpp:249-269`) with
/// 76-character MIME base64 lines and a fresh UUID so both KiCad and our clipboard paste accept it.
pub fn spice_plot_to_schematic_image_sexpr(png_bytes: &[u8]) -> String {
    use base64::Engine;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png_bytes);
    let uuid = crate::editors::library::uuid().text();
    let mut out = String::with_capacity(b64.len() + 128);
    out.push_str("(image (at 0 0)\n");
    out.push_str(&format!("  (uuid \"{uuid}\")\n"));
    out.push_str("  (data\n");
    let bytes = b64.as_bytes();
    for chunk in bytes.chunks(76) {
        out.push_str("    \"");
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push_str("\"\n");
    }
    out.push_str("  )\n)\n");
    out
}

/// Write SPICE plot PNG bytes atomically to a non-clobbering file in `dir` via a sibling
/// temporary file + `sync_all()` + `persist_noclobber`.
pub fn write_spice_png(
    dir: &Path,
    stem: &str,
    analysis: SpiceAnalysis,
    png_bytes: &[u8],
) -> Result<PathBuf, String> {
    if png_bytes.is_empty() {
        return Err("Empty PNG buffer.".into());
    }
    let mode = match analysis {
        SpiceAnalysis::OperatingPoint => "op",
        SpiceAnalysis::Transient => "tran",
        SpiceAnalysis::AcSweep => "ac",
        SpiceAnalysis::DcSweep => "dc",
        SpiceAnalysis::Batch(kind) => kind.names().0,
    };
    let clean_stem: String = stem
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '_' })
        .collect();
    let base_stem = if clean_stem.is_empty() { "spice" } else { clean_stem.as_str() };
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("Cannot create export directory {}: {e}", dir.display()))?;

    let mut tmp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| format!("Cannot create temporary PNG file in {}: {e}", dir.display()))?;
    tmp.as_file_mut()
        .write_all(png_bytes)
        .and_then(|_| tmp.as_file_mut().sync_all())
        .map_err(|e| format!("Failed writing temporary PNG file: {e}"))?;

    for idx in 1..=9999u32 {
        let name = if idx == 1 {
            format!("{base_stem}_spice_{mode}.png")
        } else {
            format!("{base_stem}_spice_{mode}_{idx}.png")
        };
        let path = dir.join(name);
        match tmp.persist_noclobber(&path) {
            Ok(_) => return Ok(path),
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
                tmp = e.file;
                continue;
            }
            Err(e) => return Err(format!("Cannot save {}: {}", path.display(), e.error)),
        }
    }
    Err("Too many existing SPICE PNG exports in destination folder.".into())
}

/// Compute `C1`/`C2` cursor coordinates, `ΔX`, `1/|ΔX|`, and interpolated per-signal `Y1`/`Y2`/`ΔY`
/// (with dB magnitude and phase degrees for AC Bode plots). The cursors are fractions of the full X range.
pub fn compute_cursor_readout(
    waveforms: &[SpiceWaveform],
    c1_frac: f64,
    c2_frac: f64,
) -> Option<CursorReadout> {
    let (min_x, max_x, bode) = visible_x_bounds(waveforms, 0.0, 1.0)?;
    let x_label = waveforms
        .iter()
        .filter(|w| w.visible && !w.x.is_empty() && !w.x_label.is_empty())
        .map(|w| w.x_label.clone())
        .next()
        .unwrap_or_else(|| "x".to_string());
    let f1 = c1_frac.clamp(0.0, 1.0);
    let f2 = c2_frac.clamp(0.0, 1.0);
    let (x1, x2) = if bode {
        let lmin = min_x.log10();
        let lmax = max_x.log10();
        (10.0_f64.powf(lmin + f1 * (lmax - lmin)), 10.0_f64.powf(lmin + f2 * (lmax - lmin)))
    } else {
        (min_x + f1 * (max_x - min_x), min_x + f2 * (max_x - min_x))
    };
    let dx = x2 - x1;
    let inv_dx = (dx.abs() > 1e-15).then(|| 1.0 / dx.abs());

    let mut signals = Vec::new();
    for wf in waveforms.iter().filter(|w| w.visible && !w.x.is_empty()) {
        if bode && wf.is_complex() {
            let Some(db1) = sample_bode_db_at(&wf.x, &wf.y, x1) else {
                continue;
            };
            let Some(db2) = sample_bode_db_at(&wf.x, &wf.y, x2) else {
                continue;
            };
            let p1 = sample_bode_phase_at(&wf.x, &wf.phase_deg, x1);
            let p2 = sample_bode_phase_at(&wf.x, &wf.phase_deg, x2);
            let dp = p1.zip(p2).map(|(a, b)| b - a);
            signals.push(CursorSignalReadout {
                name: wf.name.clone(),
                color: wf.color,
                y1: db1,
                y2: db2,
                dy: db2 - db1,
                phase1_deg: p1,
                phase2_deg: p2,
                dphase_deg: dp,
            });
        } else {
            let Some(raw_y1) = sample_waveform_at(&wf.x, &wf.y, x1) else {
                continue;
            };
            let Some(raw_y2) = sample_waveform_at(&wf.x, &wf.y, x2) else {
                continue;
            };
            signals.push(CursorSignalReadout {
                name: wf.name.clone(),
                color: wf.color,
                y1: raw_y1,
                y2: raw_y2,
                dy: raw_y2 - raw_y1,
                phase1_deg: None,
                phase2_deg: None,
                dphase_deg: None,
            });
        }
    }
    Some(CursorReadout { x_label, is_bode: bode, x1, x2, dx, inv_dx, signals })
}

/// Compute visible Y bounds over `[min_x, max_x]`, including interpolated boundary values so a
/// zoomed window containing 0 or 1 sampled vertices still frames crossing segments accurately.
fn visible_y_bounds(
    waveforms: &[SpiceWaveform],
    min_x: f64,
    max_x: f64,
    bode: bool,
    zoomed: bool,
) -> Option<(f64, f64)> {
    visible_y_bounds_filtered(waveforms, min_x, max_x, bode, zoomed, |_| true)
}

fn visible_y_bounds_filtered(
    waveforms: &[SpiceWaveform],
    min_x: f64,
    max_x: f64,
    bode: bool,
    zoomed: bool,
    keep: impl Fn(&SpiceWaveform) -> bool,
) -> Option<(f64, f64)> {
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    for wf in waveforms.iter().filter(|w| w.visible && !w.x.is_empty() && keep(w)) {
        for (&xv, &yv) in wf.x.iter().zip(wf.y.iter()) {
            if !zoomed || (xv >= min_x && xv <= max_x) {
                let val = if bode && wf.is_complex() { SpiceWaveform::mag_db(yv) } else { yv };
                min_y = min_y.min(val);
                max_y = max_y.max(val);
            }
        }
        if zoomed {
            let wf_lo = wf.x[0].min(wf.x[wf.x.len() - 1]);
            let wf_hi = wf.x[0].max(wf.x[wf.x.len() - 1]);
            if wf_lo <= max_x && wf_hi >= min_x {
                for bx in [min_x.clamp(wf_lo, wf_hi), max_x.clamp(wf_lo, wf_hi)] {
                    let sampled = if bode && wf.is_complex() {
                        sample_bode_db_at(&wf.x, &wf.y, bx)
                    } else {
                        sample_waveform_at(&wf.x, &wf.y, bx)
                    };
                    if let Some(val) = sampled {
                        min_y = min_y.min(val);
                        max_y = max_y.max(val);
                    }
                }
            }
        }
    }
    if !min_y.is_finite() || !max_y.is_finite() {
        for wf in waveforms.iter().filter(|w| w.visible && keep(w)) {
            for &yv in &wf.y {
                let val = if bode && wf.is_complex() { SpiceWaveform::mag_db(yv) } else { yv };
                min_y = min_y.min(val);
                max_y = max_y.max(val);
            }
        }
    }
    (min_y.is_finite() && max_y.is_finite()).then_some((min_y, max_y))
}

/// Emit continuous pixel subpaths across dashed (or solid-with-breaks) segments, coalescing
/// consecutive fragments that share their GPUI `f32` endpoint so densely sampled traces (e.g.
/// 10,008 samples across 700 px) emit one subpath per dash instead of thousands of sub-pixel
/// `move_to`+`line_to` strokes that GPUI drops.
fn emit_continuous_dash_segment(
    ax: f64,
    ay: f64,
    bx: f64,
    by: f64,
    last_end: &mut Option<(f32, f32)>,
    mut emit: impl FnMut(bool, f32, f32),
) {
    let (axf, ayf) = (ax as f32, ay as f32);
    let (bxf, byf) = (bx as f32, by as f32);
    if *last_end != Some((axf, ayf)) {
        emit(true, axf, ayf);
    }
    emit(false, bxf, byf);
    *last_end = Some((bxf, byf));
}

fn waveform_range_summary(
    waveforms: &[SpiceWaveform],
    show_phase: bool,
    view_x0: f64,
    view_x1: f64,
) -> Option<String> {
    waveform_range_summary_xy(waveforms, show_phase, view_x0, view_x1, 0.0, 1.0)
}

fn waveform_range_summary_xy(
    waveforms: &[SpiceWaveform],
    show_phase: bool,
    view_x0: f64,
    view_x1: f64,
    view_y0: f64,
    view_y1: f64,
) -> Option<String> {
    let frame = PlotFrame::compute_xy(waveforms, view_x0, view_x1, view_y0, view_y1, 0.0, 0.0, 100.0, 100.0)?;
    let zoomed = view_x0 > 1e-6 || view_x1 < 1.0 - 1e-6 || view_y0 > 1e-6 || view_y1 < 1.0 - 1e-6;
    let mut x_label = "x";
    for wf in waveforms.iter().filter(|w| w.visible) {
        if !wf.x_label.is_empty() {
            x_label = &wf.x_label;
        }
    }
    let ztag = if zoomed { " (zoomed)" } else { "" };
    if frame.bode {
        let db_prec = fixed_decimals_for_step(frame.span_y / 4.0, 1, 6);
        let phase_min = -180.0 + frame.view_y0 * 360.0;
        let phase_max = -180.0 + frame.view_y1 * 360.0;
        let phase_prec = fixed_decimals_for_step((phase_max - phase_min) / 4.0, 0, 6);
        let mut s = format!(
            "{x_label} (log){ztag}: [{} Hz .. {} Hz]   Mag: [{:.db_prec$} .. {:.db_prec$} dB]",
            fmt_eng_to(frame.min_x, (frame.max_x - frame.min_x) / 100.0),
            fmt_eng_to(frame.max_x, (frame.max_x - frame.min_x) / 100.0),
            frame.min_y,
            frame.max_y,
        );
        if show_phase && waveforms.iter().any(|w| w.visible && w.is_complex()) {
            s.push_str(&format!(
                "   Phase (dashed): [{phase_min:+.phase_prec$}° .. {phase_max:+.phase_prec$}°]"
            ));
        }
        return Some(s);
    }
    let mut s = format!(
        "{x_label}{ztag}: [{} .. {}]   Y: [{} .. {}]",
        fmt_eng_to(frame.min_x, (frame.max_x - frame.min_x) / 100.0),
        fmt_eng_to(frame.max_x, (frame.max_x - frame.min_x) / 100.0),
        fmt_eng_to(frame.min_y, (frame.max_y - frame.min_y) / 100.0),
        fmt_eng_to(frame.max_y, (frame.max_y - frame.min_y) / 100.0),
    );
    if frame.has_current_axis {
        s.push_str(&format!(
            "   I (right): [{}A .. {}A]",
            fmt_eng_to(frame.min_i, (frame.max_i - frame.min_i) / 100.0),
            fmt_eng_to(frame.max_i, (frame.max_i - frame.min_i) / 100.0),
        ));
    }
    Some(s)
}

fn is_sweep_axis_name(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "time" | "frequency" | "v-sweep" | "i-sweep" | "temp-sweep" | "res-sweep" | "sweep"
    )
}

/// Parse tabular `ngspice -b` stdout from `.print` and `.op` directives into structured waveforms.
/// Handles multi-table / multi-page output (such as `.print ac v(out) v(in)` emitting separate
/// `Index frequency <sig>` tables), 15-character truncated `.print` headers for long hierarchical
/// net names, and both `re,\tim` and `re,im` complex AC formats.
fn is_op_signal_key(raw: &str) -> bool {
    if is_sweep_axis_name(raw) {
        return false;
    }
    let l = raw.trim().to_ascii_lowercase();
    // ngspice truncates `.print` column headers at 15 chars, so `v(/Amplifier/OUT_LEFT)` prints
    // as `v(/amplifier/ou` without its closing `)`.
    l.starts_with("v(")
        || l.starts_with("i(")
        || l.ends_with("#branch")
        || l.starts_with('@')
}

/// Strip ngspice inline comments (`;`, `//`, and `$` outside expressions) from one physical
/// deck line before joining `+` continuations.
fn strip_spice_inline_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            b';' if depth == 0 => return &line[..i],
            b'/' if depth == 0 && i + 1 < bytes.len() && bytes[i + 1] == b'/' => {
                return &line[..i];
            }
            b'$' if depth == 0 => {
                // ngspice treats any whitespace-preceded `$` outside parentheses as an inline
                // comment whether or not whitespace follows (`$comment` and `$ comment`).
                let prev_ws = i == 0 || bytes[i - 1].is_ascii_whitespace();
                if prev_ws {
                    return &line[..i];
                }
            }
            _ => {}
        }
        i += 1;
    }
    line
}

/// Extract missing vector names reported by ngspice stderr (`vector <name> is not available`).
fn extract_missing_vectors(stderr: &str) -> Vec<String> {
    let mut missing = Vec::new();
    for line in stderr.lines() {
        let lower = line.to_ascii_lowercase();
        if let Some(pos) = lower.find("vector ") {
            let rest = &lower[pos + "vector ".len()..];
            if let Some(end) = rest.find(" is not available") {
                let name = rest[..end].trim().trim_matches('\'').trim_matches('"');
                if !name.is_empty() {
                    missing.push(name.to_string());
                }
            }
        }
        // ngspice reports missing branch currents as:
        // `Error: no such function as i, or i(nosuch) is not available.`.
        if let Some(pos) = lower.find("or i(") {
            let rest = &lower[pos + "or i(".len()..];
            if let Some(end) = rest.find(") is not available") {
                let name = rest[..end].trim().trim_matches('\'').trim_matches('"');
                if !name.is_empty() {
                    missing.push(format!("{name}#branch"));
                }
            }
        }
    }
    missing
}

fn has_unbalanced_parens(s: &str) -> bool {
    let mut depth = 0i32;
    for ch in s.chars() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth < 0 {
                    return true;
                }
            }
            _ => {}
        }
    }
    depth != 0
}

fn probe_references_missing(probe: &str, missing: &[String]) -> bool {
    if missing.is_empty() {
        return false;
    }
    let p = probe.trim().to_ascii_lowercase();
    let is_missing_voltage = |cand: &str| {
        let c = cand.trim().trim_matches(|ch| ch == '"' || ch == '\'');
        !c.is_empty() && missing.iter().any(|m| c == m)
    };
    let is_missing_current = |cand: &str| {
        let c = cand.trim().trim_matches(|ch| ch == '"' || ch == '\'');
        !c.is_empty() && missing.iter().any(|m| format!("{c}#branch") == *m)
    };
    if is_missing_voltage(&p) {
        return true;
    }
    // Extract exact `v(...)` / `i(...)` operands and quoted/bare tokens inside compound
    // expressions without substring false positives, matching `v(...)` to node vectors and
    // `i(...)` to `<src>#branch` separately.
    let bytes = p.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() && bytes[i] != b {
                i += 1;
            }
            if is_missing_voltage(&p[start..i]) {
                return true;
            }
            if i < bytes.len() {
                i += 1;
            }
            continue;
        }
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_');
        if !prev_is_ident && (b == b'v' || b == b'i') && bytes.get(i + 1) == Some(&b'(') {
            let inner_start = i + 2;
            let mut depth = 1usize;
            let mut j = inner_start;
            while j < bytes.len() && depth > 0 {
                match bytes[j] {
                    b'(' => depth += 1,
                    b')' => depth -= 1,
                    _ => {}
                }
                j += 1;
            }
            if depth == 0 {
                let inner = &p[inner_start..j - 1];
                let hit = if b == b'i' {
                    inner.split(',').any(is_missing_current)
                } else {
                    inner.split(',').any(is_missing_voltage)
                };
                if hit {
                    return true;
                }
                i = j;
                continue;
            }
        }
        if matches!(
            b,
            b'+' | b'-' | b'*' | b'/' | b'^' | b'(' | b')' | b',' | b'<' | b'>' | b'=' | b' ' | b'\t'
        ) {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len()
            && !matches!(
                bytes[i],
                b'+' | b'-' | b'*' | b'/' | b'^' | b'(' | b')' | b',' | b'<' | b'>' | b'=' | b' ' | b'\t' | b'"' | b'\''
            )
        {
            i += 1;
        }
        if is_missing_voltage(&p[start..i]) {
            return true;
        }
    }
    false
}

/// True when a `.print` line contains unbalanced parentheses in any whitespace-delimited token
/// (e.g. `v(a, b)` with a space after the comma), which causes ngspice to emit `PPerror` and
/// drop the entire `.print` line while still exiting 0.
fn print_line_has_syntax_error(probes: &[String]) -> bool {
    probes.iter().any(|tok| {
        let opens = tok.bytes().filter(|&b| b == b'(').count();
        let closes = tok.bytes().filter(|&b| b == b')').count();
        opens != closes
    })
}

#[derive(Default)]
struct PrintSpecs {
    op: Vec<String>,
    tran: Vec<String>,
    ac: Vec<String>,
    dc: Vec<String>,
}

impl PrintSpecs {
    fn from_deck(deck: &str, stderr: Option<&str>) -> Self {
        let missing = stderr.map(extract_missing_vectors).unwrap_or_default();
        let mut op_lines: Vec<Vec<String>> = Vec::new();
        let mut tran_lines: Vec<Vec<String>> = Vec::new();
        let mut ac_lines: Vec<Vec<String>> = Vec::new();
        let mut dc_lines: Vec<Vec<String>> = Vec::new();

        // Strip inline comments on each physical line before joining SPICE `+` continuations.
        let mut logical_lines: Vec<String> = Vec::new();
        for raw in deck.lines() {
            let t = raw.trim();
            if t.is_empty() || t.starts_with('*') || t.starts_with(';') {
                continue;
            }
            let stripped = strip_spice_inline_comment(t).trim();
            if stripped.is_empty() {
                continue;
            }
            if let Some(rest) = stripped.strip_prefix('+') {
                if let Some(last) = logical_lines.last_mut() {
                    let r = rest.trim();
                    if !r.is_empty() {
                        last.push(' ');
                        last.push_str(r);
                    }
                }
            } else {
                logical_lines.push(stripped.to_string());
            }
        }
        let mut subckt_depth = 0usize;
        let mut control_depth = 0usize;
        for line in &logical_lines {
            let mut toks = line.split_whitespace();
            let Some(first) = toks.next() else { continue };
            let head = first.to_ascii_lowercase();
            match head.as_str() {
                ".subckt" => {
                    subckt_depth += 1;
                    continue;
                }
                ".ends" => {
                    subckt_depth = subckt_depth.saturating_sub(1);
                    continue;
                }
                ".control" => {
                    control_depth += 1;
                    continue;
                }
                ".endc" => {
                    control_depth = control_depth.saturating_sub(1);
                    continue;
                }
                _ => {}
            }
            if subckt_depth > 0 || control_depth > 0 || head != ".print" {
                continue;
            }
            let Some(kind_tok) = toks.next() else { continue };
            let probes: Vec<String> = toks.map(str::to_string).collect();
            if probes.is_empty()
                || print_line_has_syntax_error(&probes)
                || probes.iter().any(|p| probe_references_missing(p, &missing))
            {
                continue;
            }
            let target = match kind_tok.to_ascii_lowercase().as_str() {
                "op" => &mut op_lines,
                "tran" => &mut tran_lines,
                "ac" | "sp" => &mut ac_lines,
                "dc" => &mut dc_lines,
                _ => continue,
            };
            target.push(probes);
        }
        Self {
            op: op_lines.into_iter().flatten().collect(),
            tran: tran_lines.into_iter().flatten().collect(),
            ac: ac_lines.into_iter().flatten().collect(),
            dc: dc_lines.into_iter().flatten().collect(),
        }
    }

    fn sweep_probes(&self, x_label: &str) -> (&[String], usize) {
        let l = x_label.trim().to_ascii_lowercase();
        if l == "time" {
            (&self.tran, 0)
        } else if l == "frequency" {
            (&self.ac, 1)
        } else {
            (&self.dc, 2)
        }
    }
}

fn is_op_table_first_col(col: &str, op_probes: &[String], op_cursor: Option<usize>) -> bool {
    if is_sweep_axis_name(col) {
        return false;
    }
    if is_op_signal_key(col) {
        return true;
    }
    if let Some(cur) = op_cursor
        && op_probes.get(cur).is_some_and(|p| probe_matches_header(p, col))
    {
        return true;
    }
    op_probes.iter().any(|p| probe_matches_header(p, col))
}

/// True when `hdr` looks like an ngspice 15-character truncated `.print` header rather than a
/// complete node/branch name.
fn is_truncated_ngspice_header(hdr: &str) -> bool {
    let l = hdr.trim().to_ascii_lowercase();
    l.len() >= 15 && !l.ends_with(')') && !l.ends_with("#branch")
}

/// Collect OP column count and emitted non-continuation sweep headers (`row_idx == 0`) per
/// analysis kind (`[tran, ac, dc]`) so two-pass ordered recovery can restore full probe names
/// unambiguously even when an unparseable sibling formula was dropped by ngspice.
fn collect_emitted_print_headers(stdout: &str, op_probes: &[String]) -> (usize, [Vec<String>; 3]) {
    let mut op_cols = 0usize;
    let mut headers: [Vec<String>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    let mut pending: Option<(usize, Vec<String>)> = None;
    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("---") || line.starts_with('\u{c}') {
            continue;
        }
        if line.starts_with("Index") {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 2 && is_op_table_first_col(cols[1], op_probes, Some(op_cols)) {
                op_cols += cols.len() - 1;
                pending = None;
                continue;
            }
            if cols.len() >= 3 {
                let l = cols[1].to_ascii_lowercase();
                let kind_idx = if l == "time" { 0 } else if l == "frequency" { 1 } else { 2 };
                pending = Some((kind_idx, cols[2..].iter().map(|s| (*s).to_string()).collect()));
            } else {
                pending = None;
            }
            continue;
        }
        if let Some((kind_idx, hdrs)) = pending.as_ref() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 + hdrs.len()
                && let Ok(row_idx) = parts[0].parse::<usize>()
                && parts[1].parse::<f64>().is_ok()
            {
                if row_idx == 0 {
                    headers[*kind_idx].extend(hdrs.iter().cloned());
                }
                pending = None;
            }
        }
    }
    (op_cols, headers)
}

/// Match emitted sweep column headers against `.print` probes in order using two greedy passes
/// (left-to-right earliest match and right-to-left latest match). Returns `Some(probe)` only for
/// columns where both passes agree on the exact same probe index.
fn match_ordered_sweep_headers<'a>(
    probes: &'a [String],
    headers: &[String],
) -> Vec<Option<&'a str>> {
    let n = headers.len();
    if n == 0 || probes.is_empty() || n > probes.len() {
        return vec![None; n];
    }
    let mut earliest = vec![0usize; n];
    let mut p = 0usize;
    for (j, hdr) in headers.iter().enumerate() {
        while p < probes.len() && !probe_matches_header(&probes[p], hdr) {
            p += 1;
        }
        if p >= probes.len() {
            return vec![None; n];
        }
        earliest[j] = p;
        p += 1;
    }
    let mut latest = vec![0usize; n];
    let mut q = probes.len();
    for j in (0..n).rev() {
        let mut found = None;
        while q > 0 {
            q -= 1;
            if probe_matches_header(&probes[q], &headers[j]) {
                found = Some(q);
                break;
            }
        }
        let Some(idx) = found else {
            return vec![None; n];
        };
        latest[j] = idx;
    }
    (0..n)
        .map(|j| (earliest[j] == latest[j]).then(|| probes[earliest[j]].as_str()))
        .collect()
}

/// True when a full `.print` probe expression `probe` is consistent with ngspice's (possibly
/// 15-character truncated) column header `hdr`.
fn header_matches_candidate(cand: &str, h: &str) -> bool {
    cand == h || (h.len() >= 15 && cand.starts_with(h))
}

fn probe_matches_header(probe: &str, hdr: &str) -> bool {
    let p = probe.trim().to_ascii_lowercase();
    let h = hdr.trim().to_ascii_lowercase();
    if header_matches_candidate(&p, &h) {
        return true;
    }
    // ngspice strips quotes from vector names in printed column headers
    // (e.g. `"/out"-V(/in,/out)` -> `/out-v(/in,/out`).
    let p_unquoted: String = p.chars().filter(|&c| c != '"' && c != '\'').collect();
    if p_unquoted != p && header_matches_candidate(&p_unquoted, &h) {
        return true;
    }
    // `i(V1)` or `i(V12345678)` prints as `v1#branch` / `v12345678#branc` (truncated to 15 chars).
    if is_single_wrapped_call(&p, "i(")
        && let Some(inner) = p.strip_prefix("i(").and_then(|s| s.strip_suffix(')'))
    {
        let branch = format!("{inner}#branch");
        if header_matches_candidate(&branch, &h) {
            return true;
        }
    }
    // A lone two-node differential voltage `v(a,b)` (or `v("a","b")`) prints as `v(a)-v(b)` in ngspice.
    if is_single_wrapped_call(&p, "v(")
        && let Some(inner) = p.strip_prefix("v(").and_then(|s| s.strip_suffix(')'))
        && let Some((a, b)) = inner.split_once(',')
        && !b.contains(',')
    {
        let a = a.trim().trim_matches(|c| c == '"' || c == '\'');
        let b = b.trim().trim_matches(|c| c == '"' || c == '\'');
        let diff = format!("v({a})-v({b})");
        if header_matches_candidate(&diff, &h) {
            return true;
        }
    }
    false
}

/// Normalize a full `.print op` probe name when paired with an ngspice header (converting
/// `i(V12345678)` -> `v12345678#branch` whenever `source#branch` starts with the truncated header,
/// so it merges cleanly with `Source Current` summaries).
fn normalize_op_probe_name(probe: &str, hdr: &str) -> String {
    let p = probe.trim();
    let h = hdr.trim().to_ascii_lowercase();
    if let Some(inner) = p
        .strip_prefix("i(")
        .or_else(|| p.strip_prefix("I("))
        .and_then(|s| s.strip_suffix(')'))
    {
        let branch = format!("{}#branch", inner.to_ascii_lowercase());
        if branch == h || branch.starts_with(&h) {
            return branch;
        }
    }
    p.to_string()
}

pub fn parse_ngspice_output(stdout: &str) -> SpiceRunResult {
    parse_ngspice_output_with_context(stdout, None, None)
}

pub fn parse_ngspice_output_with_deck(stdout: &str, deck: Option<&str>) -> SpiceRunResult {
    parse_ngspice_output_with_context(stdout, deck, None)
}

pub fn parse_ngspice_output_with_context(
    stdout: &str,
    deck: Option<&str>,
    stderr: Option<&str>,
) -> SpiceRunResult {
    let specs = deck
        .map(|d| PrintSpecs::from_deck(d, stderr))
        .unwrap_or_default();
    let (emitted_op_cols, emitted_sweep_headers) =
        collect_emitted_print_headers(stdout, &specs.op);
    let op_spec_valid = !specs.op.is_empty() && emitted_op_cols == specs.op.len();
    let sweep_resolved: [Vec<Option<&str>>; 3] = [
        match_ordered_sweep_headers(&specs.tran, &emitted_sweep_headers[0]),
        match_ordered_sweep_headers(&specs.ac, &emitted_sweep_headers[1]),
        match_ordered_sweep_headers(&specs.dc, &emitted_sweep_headers[2]),
    ];
    let mut waveforms: Vec<SpiceWaveform> = Vec::new();
    let mut op_values: Vec<(String, f64)> = Vec::new();
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SummaryKind {
        NodeVoltage,
        SourceCurrent,
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum SummaryState {
        Off,
        /// Saw the `Node Voltage` or `Source Current` header; allow dashed rules and blank
        /// lines before the first data row (exact ngspice `.op` format).
        AwaitingRows(SummaryKind),
        /// Already read at least one data row; a blank line ends the section.
        ReadingRows(SummaryKind),
    }
    let mut active_indices: Vec<usize> = Vec::new();
    let mut current_group_indices: Vec<usize> = Vec::new();
    let mut current_group_x_label = String::new();
    let mut pending_table: Option<(String, Vec<String>)> = None;
    let mut sweep_cursors = [0usize; 3]; // 0 = tran, 1 = ac, 2 = dc
    let mut op_cursor = 0usize;
    let mut in_table = false;
    let mut op_table_cols: Vec<String> = Vec::new();
    let mut summary_state = SummaryState::Off;
    let mut suppress_summary = false;

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            if matches!(summary_state, SummaryState::ReadingRows(_)) {
                summary_state = SummaryState::Off;
            }
            continue;
        }
        if line.starts_with("---") || line.starts_with('\u{c}') {
            continue;
        }
        let lower_line = line.to_ascii_lowercase();
        let heading_tokens: Vec<&str> = lower_line.split_whitespace().collect();
        if lower_line.contains("initial transient solution") {
            summary_state = SummaryState::Off;
            suppress_summary = true;
            continue;
        }
        if lower_line.starts_with("no. of data rows") {
            // Each ngspice analysis block ends with `No. of Data Rows : N`; clear any
            // `Initial Transient Solution` suppression so a following `.op` block is parsed.
            summary_state = SummaryState::Off;
            suppress_summary = false;
            continue;
        }
        if !suppress_summary
            && (lower_line.contains("voltage source currents")
                || heading_tokens.as_slice() == ["source", "current"]
                || lower_line.starts_with("source current:"))
        {
            summary_state = SummaryState::AwaitingRows(SummaryKind::SourceCurrent);
            continue;
        }
        if !suppress_summary && heading_tokens.as_slice() == ["node", "voltage"] {
            summary_state = SummaryState::AwaitingRows(SummaryKind::NodeVoltage);
            continue;
        }
        if line.starts_with("Index") {
            summary_state = SummaryState::Off;
            suppress_summary = false;
            let cols: Vec<String> = line.split_whitespace().map(|s| s.to_string()).collect();
            let first_is_op_col = cols
                .get(1)
                .is_some_and(|c| is_op_table_first_col(c, &specs.op, Some(op_cursor)));
            if cols.len() >= 2 && first_is_op_col {
                // Operating point table: `Index v(in) v(out)` or `Index v12345678#branc` (no X-axis column).
                // Map truncated headers back to full `.print op` probe names positionally ONLY when
                // the emitted OP column count matches `specs.op.len()`, so any mismatch never shifts
                // values onto the wrong node name (preserving accurate summary values).
                let raw_cols = &cols[1..];
                let mut resolved_cols = Vec::with_capacity(raw_cols.len());
                for (j, hdr) in raw_cols.iter().enumerate() {
                    if op_spec_valid
                        && let Some(probe) = specs.op.get(op_cursor + j)
                        && probe_matches_header(probe, hdr)
                    {
                        resolved_cols.push(normalize_op_probe_name(probe, hdr));
                    } else if is_truncated_ngspice_header(hdr) {
                        let dup_count = op_values
                            .iter()
                            .map(|(k, _)| k.as_str())
                            .chain(resolved_cols.iter().map(String::as_str))
                            .filter(|k| {
                                k.eq_ignore_ascii_case(hdr)
                                    || k.to_ascii_lowercase()
                                        .starts_with(&format!("{} #", hdr.to_ascii_lowercase()))
                            })
                            .count();
                        if dup_count > 0 {
                            resolved_cols.push(format!("{hdr} #{}", dup_count + 1));
                        } else {
                            resolved_cols.push(hdr.clone());
                        }
                    } else {
                        resolved_cols.push(hdr.clone());
                    }
                }
                op_cursor += raw_cols.len();
                op_table_cols = resolved_cols;
                in_table = false;
                pending_table = None;
                active_indices.clear();
                continue;
            }
            op_table_cols.clear();
            active_indices.clear();
            if cols.len() >= 3 {
                pending_table = Some((cols[1].clone(), cols[2..].to_vec()));
                in_table = true;
            } else {
                pending_table = None;
                in_table = false;
            }
            continue;
        }

        if !op_table_cols.is_empty() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 1 + op_table_cols.len() && parts[0].parse::<usize>().is_ok() {
                for (idx, name) in op_table_cols.iter().enumerate() {
                    if let Ok(v) = parts[1 + idx].parse::<f64>() {
                        if let Some(existing) = op_values
                            .iter_mut()
                            .find(|(k, _)| k.eq_ignore_ascii_case(name))
                        {
                            *existing = (name.clone(), v);
                        } else {
                            op_values.push((name.clone(), v));
                        }
                    }
                }
                op_table_cols.clear();
                continue;
            }
        }

        if in_table {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let expected_cols = pending_table
                .as_ref()
                .map(|(_, h)| h.len())
                .unwrap_or(active_indices.len());
            if expected_cols > 0
                && parts.len() >= 2 + expected_cols
                && let Ok(row_idx) = parts[0].parse::<usize>()
                && let Ok(xv) = parts[1].parse::<f64>()
            {
                if let Some((x_label, headers)) = pending_table.take() {
                    if row_idx > 0
                        && current_group_x_label == x_label
                        && current_group_indices.len() == headers.len()
                    {
                        // Continuation page of the current probe group (e.g. row 50..78).
                        active_indices = current_group_indices.clone();
                    } else {
                        // New probe group (row index restarted at 0): create distinct waveforms
                        // per column, using two-pass ordered full-name restoration whenever the
                        // emitted header unambiguously maps to a `.print` probe.
                        let (_, kind_idx) = specs.sweep_probes(&x_label);
                        let cursor = sweep_cursors[kind_idx];
                        let mut group = Vec::with_capacity(headers.len());
                        for (j, hdr) in headers.iter().enumerate() {
                            let name = if let Some(Some(probe)) =
                                sweep_resolved[kind_idx].get(cursor + j)
                            {
                                strip_synthetic_zero_plus(probe)
                            } else {
                                // Without a matching spec, disambiguate colliding 15-char truncated
                                // headers so two columns never merge into one waveform.
                                let clean_hdr = strip_synthetic_zero_plus(hdr);
                                let dup_count = waveforms
                                    .iter()
                                    .filter(|w| w.x_label == x_label && (w.name == clean_hdr || w.name.starts_with(&format!("{clean_hdr} #"))))
                                    .count();
                                if dup_count > 0 {
                                    format!("{clean_hdr} #{}", dup_count + 1)
                                } else {
                                    clean_hdr
                                }
                            };
                            let idx = waveforms.len();
                            waveforms.push(SpiceWaveform {
                                name,
                                x_label: x_label.clone(),
                                x: Vec::new(),
                                y: Vec::new(),
                                phase_deg: Vec::new(),
                                color: TRACE_PALETTE[idx % TRACE_PALETTE.len()],
                                visible: true,
                            });
                            group.push(idx);
                        }
                        sweep_cursors[kind_idx] = cursor + headers.len();
                        current_group_x_label = x_label;
                        current_group_indices = group.clone();
                        active_indices = group;
                    }
                }
                let mut tok_idx = 2;
                let mut parsed: Vec<(usize, f64, Option<f64>)> =
                    Vec::with_capacity(active_indices.len());
                let mut ok = true;
                for &wf_idx in &active_indices {
                    if tok_idx >= parts.len() {
                        ok = false;
                        break;
                    }
                    let tok = parts[tok_idx];
                    tok_idx += 1;
                    if let Some(re_str) = tok.strip_suffix(',') {
                        // ngspice AC format: `<re>,\t<im>` (whitespace after comma)
                        if tok_idx >= parts.len() {
                            ok = false;
                            break;
                        }
                        let im_str = parts[tok_idx];
                        tok_idx += 1;
                        match (re_str.parse::<f64>(), im_str.parse::<f64>()) {
                            (Ok(r), Ok(i)) => {
                                parsed.push((
                                    wf_idx,
                                    (r * r + i * i).sqrt(),
                                    Some(i.atan2(r).to_degrees()),
                                ));
                            }
                            _ => {
                                ok = false;
                                break;
                            }
                        }
                    } else if let Some((re_str, im_str)) = tok.split_once(',') {
                        // Compact complex format: `<re>,<im>`
                        match (re_str.parse::<f64>(), im_str.parse::<f64>()) {
                            (Ok(r), Ok(i)) => {
                                parsed.push((
                                    wf_idx,
                                    (r * r + i * i).sqrt(),
                                    Some(i.atan2(r).to_degrees()),
                                ));
                            }
                            _ => {
                                ok = false;
                                break;
                            }
                        }
                    } else if let Ok(v) = tok.parse::<f64>() {
                        parsed.push((wf_idx, v, None));
                    } else {
                        ok = false;
                        break;
                    }
                }
                if ok && parsed.len() == active_indices.len() {
                    for (wf_idx, yv, ph) in parsed {
                        let wf = &mut waveforms[wf_idx];
                        wf.x.push(xv);
                        wf.y.push(yv);
                        if let Some(deg) = ph {
                            wf.phase_deg.push(deg);
                        }
                    }
                    continue;
                }
            }
        }

        // Operating point & `.meas` key = value lines (e.g. "v(out) = 1.650000e+00",
        // "vfinal = 2.500000e+00"), skipping only ngspice's timing footer keys so bare
        // `.meas` results remain visible while timing lines never leak into `op_values` or CSV.
        if let Some((lhs, rhs)) = line.split_once('=') {
            let key = lhs.trim();
            let lower_key = key.to_ascii_lowercase();
            let is_timing_footer = lower_key.starts_with("total analysis time")
                || lower_key.starts_with("total elapsed time");
            if !key.is_empty()
                && !is_timing_footer
                && let Ok(val) = rhs.trim().parse::<f64>()
            {
                if let Some(existing) = op_values
                    .iter_mut()
                    .find(|(k, _)| k.eq_ignore_ascii_case(key))
                {
                    *existing = (key.to_string(), val);
                } else {
                    op_values.push((key.to_string(), val));
                }
            }
            continue;
        }

        // Operating point summary lines without `=` (`Node   Voltage` and `Source   Current`),
        // excluded when inside `.tran`'s `Initial Transient Solution`. Indexed `.print op`
        // rows upsert over summary entries so indexed precision takes precedence.
        if let SummaryState::AwaitingRows(kind) | SummaryState::ReadingRows(kind) = summary_state {
            let parts: Vec<&str> = line.split_whitespace().collect();
            let is_valid = match kind {
                SummaryKind::SourceCurrent => {
                    parts.len() == 2 && parts[0].to_ascii_lowercase().ends_with("#branch")
                }
                SummaryKind::NodeVoltage => parts.len() == 2 && !parts[0].is_empty(),
            };
            if is_valid && let Ok(val) = parts[1].parse::<f64>() {
                summary_state = SummaryState::ReadingRows(kind);
                let key = match kind {
                    SummaryKind::SourceCurrent => parts[0].to_string(),
                    SummaryKind::NodeVoltage => {
                        let lower_node = parts[0].to_ascii_lowercase();
                        if lower_node.ends_with("#branch") {
                            parts[0].to_string()
                        } else if lower_node.starts_with("v(")
                            && lower_node.ends_with(')')
                            && parts[0].len() > 3
                        {
                            // ngspice prints all-digit node names already wrapped as `V(2)`;
                            // normalize to `v(2)` so it merges with indexed `.print op v(2)`.
                            format!("v({})", &parts[0][2..parts[0].len() - 1])
                        } else {
                            format!("v({})", parts[0])
                        }
                    }
                };
                if !op_values.iter().any(|(k, _)| k.eq_ignore_ascii_case(&key)) {
                    op_values.push((key, val));
                }
            } else {
                summary_state = SummaryState::Off;
            }
        }
    }

    let waveforms = split_nested_dc_waveforms(waveforms, deck);
    SpiceRunResult {
        waveforms,
        op_values,
        raw_log: stdout.to_string(),
    }
}

/// Strip a two-source DC family suffix (`"v(out) [V2=1]"` -> `"v(out)"`) so workbook saves,
/// current detection, and signal unit inference operate on the underlying probe name.
fn waveform_base_signal_name(name: &str) -> &str {
    let trimmed = name.trim();
    if let Some(idx) = trimmed.rfind(" [")
        && trimmed.ends_with(']')
    {
        return trimmed[..idx].trim_end();
    }
    trimmed
}

/// Detect a two-source `.dc` card in `deck`: returns `Some(Some((src2, start2, step2)))` when the
/// outer sweep has numeric start/step, `Some(None)` when a 9-token nested `.dc` card uses SPICE
/// parameter expressions (e.g. `{vstart}`), or `None` when no nested `.dc` card is present.
fn extract_dc_outer_sweep(deck: &str) -> Option<Option<(String, f64, f64)>> {
    let mut lines = deck.lines().peekable();
    while let Some(raw) = lines.next() {
        let trimmed = raw.trim();
        let code = strip_spice_inline_comment(trimmed).trim();
        let first = code.split_whitespace().next().unwrap_or("");
        if !first.eq_ignore_ascii_case(".dc") {
            continue;
        }
        let mut joined = code.to_string();
        while let Some(&next) = lines.peek() {
            let nt = next.trim();
            if is_spice_continuation_spacer(nt) {
                lines.next();
                continue;
            }
            let nc = strip_spice_inline_comment(nt).trim();
            if let Some(rest) = nc.strip_prefix('+') {
                lines.next();
                joined.push(' ');
                joined.push_str(rest.trim());
            } else {
                break;
            }
        }
        let toks = tokenize_spice_command(&joined).ok()?;
        if toks.len() == 9 {
            let numeric = parse_spice_value(&toks[6])
                .zip(parse_spice_value(&toks[8]))
                .map(|(start2, step2)| (toks[5].clone(), start2, step2));
            return Some(numeric);
        }
    }
    None
}

/// Split nested two-source DC sweep waveforms wherever the sweep axis `x` jumps back opposite to
/// its inner sweep direction into separate monotonic curves (`v(out) [V2=0]`, `v(out) [V2=1]`, ...),
/// eliminating false diagonal return strokes and ambiguous cursor interpolation.
fn split_nested_dc_waveforms(
    waveforms: Vec<SpiceWaveform>,
    deck: Option<&str>,
) -> Vec<SpiceWaveform> {
    let nested_dc = deck.and_then(extract_dc_outer_sweep);
    let outer = nested_dc.as_ref().and_then(|o| o.as_ref());
    let mut out = Vec::with_capacity(waveforms.len());
    let mut color_idx = 0usize;
    for wf in waveforms {
        let is_dc_axis = matches!(
            wf.x_label.trim().to_ascii_lowercase().as_str(),
            "v-sweep" | "i-sweep" | "temp-sweep" | "res-sweep" | "sweep"
        );
        if !is_dc_axis || wf.is_complex() || wf.x.len() < 2 {
            out.push(wf);
            color_idx += 1;
            continue;
        }
        let first_dir = wf.x.windows(2).find_map(|w| {
            let d = w[1] - w[0];
            (d.abs() > 0.0).then_some(d > 0.0)
        });
        let mut splits = Vec::new();
        if let Some(ascending) = first_dir {
            for i in 1..wf.x.len() {
                let reset = if ascending {
                    wf.x[i] < wf.x[i - 1]
                } else {
                    wf.x[i] > wf.x[i - 1]
                };
                if reset {
                    splits.push(i);
                }
            }
        } else if nested_dc.is_some() {
            // Single-point inner sweep on a confirmed two-source `.dc` deck (including outer
            // parameter expressions like `.dc V1 0 0 1 V2 {vstart} 2 1` -> `X=[0,0,0]`): split
            // each outer step into a 1-point curve.
            splits.extend(1..wf.x.len());
        }
        if splits.is_empty() {
            out.push(wf);
            color_idx += 1;
            continue;
        }
        let mut start = 0usize;
        splits.push(wf.x.len());
        for (curve_idx, end) in splits.into_iter().enumerate() {
            if end <= start {
                continue;
            }
            let suffix = if let Some((src2, s2, step2)) = outer {
                format!("[{src2}={}]", fmt_eng_to(s2 + (curve_idx as f64) * step2, step2.abs()))
            } else {
                format!("[#{}]", curve_idx + 1)
            };
            out.push(SpiceWaveform {
                name: format!("{} {suffix}", wf.name),
                x_label: wf.x_label.clone(),
                x: wf.x[start..end].to_vec(),
                y: wf.y[start..end].to_vec(),
                phase_deg: Vec::new(),
                visible: wf.visible,
                color: TRACE_PALETTE[color_idx % TRACE_PALETTE.len()],
            });
            color_idx += 1;
            start = end;
        }
    }
    out
}

fn combine_ngspice_logs(stdout: &str, stderr: &str) -> String {
    match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (true, true) => String::new(),
        (false, true) => stdout.to_string(),
        (true, false) => stderr.to_string(),
        (false, false) => format!("{}\n--- stderr ---\n{}", stdout.trim_end(), stderr.trim_end()),
    }
}

/// Return `[tran, ac, dc]` flags for top-level `.print tran|ac|dc` lines in `deck`.
fn requested_print_sweeps(deck: &str) -> [bool; 3] {
    let mut out = [false; 3];
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    for raw in deck.lines() {
        let t = raw.trim();
        if t.is_empty() || t.starts_with('*') || t.starts_with(';') {
            continue;
        }
        let stripped = strip_spice_inline_comment(t).trim();
        if stripped.is_empty() {
            continue;
        }
        let mut toks = stripped.split_whitespace();
        let Some(first) = toks.next() else { continue };
        let head = first.to_ascii_lowercase();
        match head.as_str() {
            ".subckt" => subckt_depth += 1,
            ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
            ".control" => control_depth += 1,
            ".endc" => control_depth = control_depth.saturating_sub(1),
            ".print" if subckt_depth == 0 && control_depth == 0 => {
                if let Some(kind) = toks.next() {
                    match kind.to_ascii_lowercase().as_str() {
                        "tran" => out[0] = true,
                        "ac" | "sp" => out[1] = true,
                        "dc" => out[2] = true,
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// True when `deck` contains a top-level sweep directive (`.tran`, `.ac`, `.dc`, or
/// `.print tran|ac|dc`) outside `.subckt`/`.control` blocks.
fn deck_requests_sweep(deck: &str) -> bool {
    let prints = requested_print_sweeps(deck);
    if prints.iter().any(|&b| b) {
        return true;
    }
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    for raw in deck.lines() {
        let t = raw.trim();
        if t.is_empty() || t.starts_with('*') || t.starts_with(';') {
            continue;
        }
        let stripped = strip_spice_inline_comment(t).trim();
        if stripped.is_empty() {
            continue;
        }
        let Some(first) = stripped.split_whitespace().next() else { continue };
        match first.to_ascii_lowercase().as_str() {
            ".subckt" => subckt_depth += 1,
            ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
            ".control" => control_depth += 1,
            ".endc" => control_depth = control_depth.saturating_sub(1),
            ".tran" | ".ac" | ".dc" if subckt_depth == 0 && control_depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// Pick the most informative diagnostic line from `ngspice` stderr in strict priority order:
/// 1. `vector ... is not available` (e.g. `checkvalid` missing vector)
/// 2. `PPerror` (including the following non-empty offending-text line when present)
/// 3. `Error:`
/// 4. `Warning:`
/// 5. First non-boilerplate line (skipping `Note:`, `Compatibility modes`, etc.)
fn first_useful_ngspice_stderr_line(stderr: &str) -> Option<String> {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    let mut not_avail: Option<String> = None;
    let mut pperror: Option<String> = None;
    let mut error_line: Option<String> = None;
    let mut warning_line: Option<String> = None;
    let mut other_line: Option<String> = None;
    for (idx, &line) in lines.iter().enumerate() {
        if line.starts_with("---") {
            continue;
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("note:")
            || lower.starts_with("compatibility modes")
            || lower.starts_with("circuit:")
            || lower.starts_with("doing analysis")
            || lower.starts_with("no. of data rows")
        {
            continue;
        }
        if not_avail.is_none() && lower.contains("is not available") {
            not_avail = Some(line.to_string());
        } else if pperror.is_none() && lower.contains("pperror") {
            let next = lines
                .get(idx + 1)
                .copied()
                .filter(|n| !n.starts_with("---"));
            pperror = Some(match next {
                Some(n) => format!("{line}: {n}"),
                None => line.to_string(),
            });
        } else if error_line.is_none() && lower.starts_with("error:") {
            error_line = Some(line.to_string());
        } else if warning_line.is_none() && lower.starts_with("warning:") {
            warning_line = Some(line.to_string());
        } else if other_line.is_none() {
            other_line = Some(line.to_string());
        }
    }
    not_avail
        .or(pperror)
        .or(error_line)
        .or(warning_line)
        .or(other_line)
}

/// Return a visible warning when `ngspice` exited 0 with missing output:
/// - No waveforms returned while either `op_values` is also empty or a sweep was requested.
/// - Some waveforms returned, or `.op` succeeded, but a requested `.print tran|ac|dc` sweep
///   returned zero traces or stderr reported a missing vector (`is not available`) or `PPerror`.
pub fn empty_run_warning(deck: &str, result: &SpiceRunResult, stderr: &str) -> Option<String> {
    let lower_err = stderr.to_ascii_lowercase();
    let stderr_missing_or_syntax =
        lower_err.contains("is not available") || lower_err.contains("pperror");
    let format_with_detail = |prefix: &str| -> String {
        if let Some(detail) = first_useful_ngspice_stderr_line(stderr) {
            let sep = if detail.ends_with('.') { "" } else { "." };
            format!("{prefix}: {detail}{sep} Open the console for the full log.")
        } else {
            format!("{prefix}. Open the console for the full log.")
        }
    };

    if result.waveforms.is_empty() {
        if result.op_values.is_empty() || deck_requests_sweep(deck) {
            return Some(format_with_detail("ngspice ran but returned nothing to plot"));
        }
        if stderr_missing_or_syntax {
            return Some(format_with_detail("Some requested signals are missing"));
        }
        return None;
    }

    let req_prints = requested_print_sweeps(deck);
    let mut got_sweeps = [false; 3];
    for wf in &result.waveforms {
        let xl = wf.x_label.trim().to_ascii_lowercase();
        if xl == "time" {
            got_sweeps[0] = true;
        } else if xl == "frequency" {
            got_sweeps[1] = true;
        } else {
            got_sweeps[2] = true;
        }
    }
    let sweep_names = ["transient", "AC", "DC"];
    let missing_sweeps: Vec<&str> = (0..3)
        .filter(|&i| req_prints[i] && !got_sweeps[i])
        .map(|i| sweep_names[i])
        .collect();
    if !missing_sweeps.is_empty() {
        let prefix = format!(
            "Some requested signals are missing (no {} trace)",
            missing_sweeps.join(", ")
        );
        return Some(format_with_detail(&prefix));
    }
    if stderr_missing_or_syntax {
        return Some(format_with_detail("Some requested signals are missing"));
    }
    let specs = PrintSpecs::from_deck(deck, None);
    let expected_counts = [specs.tran.len(), specs.ac.len(), specs.dc.len()];
    let mut got_unique: [Vec<String>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for wf in &result.waveforms {
        let xl = wf.x_label.trim().to_ascii_lowercase();
        let idx = if xl == "time" {
            0
        } else if xl == "frequency" {
            1
        } else {
            2
        };
        let base = waveform_base_signal_name(&wf.name).to_ascii_lowercase();
        if !got_unique[idx].contains(&base) {
            got_unique[idx].push(base);
        }
    }
    for i in 0..3 {
        if got_sweeps[i] && expected_counts[i] > got_unique[i].len() {
            return Some(format_with_detail("Some requested signals could not be plotted"));
        }
    }
    None
}

/// Execute `ngspice -b` on a SPICE netlist deck in an isolated temporary directory and parse
/// the resulting waveforms.
pub fn run_ngspice(deck: &str) -> Result<SpiceRunResult, String> {
    run_ngspice_in(deck, None)
}

/// KiCad `NGSPICE_COMPATIBILITY_MODE` (`eeschema/sim/spice_settings.h`, `ngspice.cpp:501-515`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NgspiceCompatMode {
    /// 0: use the solver default, without startup files.
    UserConfig,
    /// 1: pure ngspice (`-n`, no compatibility mode selected).
    Ngspice,
    /// 2: PSpice (`-n -D ngbehavior=psa`).
    Pspice,
    /// 3: LTspice (`-n -D ngbehavior=lta`).
    Ltspice,
    /// 4: LTspice + PSpice (`-n -D ngbehavior=ltpsa`, KiCad default).
    LtPspice,
    /// 5: HSPICE (`-n -D ngbehavior=hsa`).
    Hspice,
}

impl Default for NgspiceCompatMode {
    fn default() -> Self {
        Self::LtPspice
    }
}

impl NgspiceCompatMode {
    pub fn from_kicad_model_mode(raw: i64) -> Self {
        match raw {
            0 => Self::UserConfig,
            1 => Self::Ngspice,
            2 => Self::Pspice,
            3 => Self::Ltspice,
            4 => Self::LtPspice,
            5 => Self::Hspice,
            _ => Self::LtPspice,
        }
    }

    /// Parse `/schematic/ngspice/model_mode` from `.kicad_pro` JSON text, defaulting to
    /// `LtPspice` when absent, malformed, or out of range (`spice_settings.cpp:53-57`).
    pub fn from_project_json(text: &str) -> Self {
        serde_json::from_str::<serde_json::Value>(text)
            .ok()
            .and_then(|v| v.pointer("/schematic/ngspice/model_mode")?.as_i64())
            .map(Self::from_kicad_model_mode)
            .unwrap_or_default()
    }

    /// Read `/schematic/ngspice/model_mode` from `<stem>.kicad_pro` if present.
    pub fn from_project_path(pro_path: &Path) -> Self {
        std::fs::read_to_string(pro_path)
            .ok()
            .map(|t| Self::from_project_json(&t))
            .unwrap_or_default()
    }

    /// All compatibility modes disable user and project startup files.
    pub fn cli_args(self) -> &'static [&'static str] {
        match self {
            Self::UserConfig | Self::Ngspice => &["-n"],
            Self::Pspice => &["-n", "-D", "ngbehavior=psa"],
            Self::Ltspice => &["-n", "-D", "ngbehavior=lta"],
            Self::LtPspice => &["-n", "-D", "ngbehavior=ltpsa"],
            Self::Hspice => &["-n", "-D", "ngbehavior=hsa"],
        }
    }
}

/// Resolve models under `project_dir`, then run the closed deck in a private directory.
pub fn run_ngspice_in(deck: &str, project_dir: Option<&Path>) -> Result<SpiceRunResult, String> {
    run_ngspice_cancellable(deck, project_dir, None).result
}

/// Execute `ngspice -b` with KiCad's default compatibility mode (`ltpsa`) and cooperative
/// cancellation.
pub fn run_ngspice_cancellable(
    deck: &str,
    project_dir: Option<&Path>,
    cancel: Option<&SpiceCancel>,
) -> SpiceRunOutcome {
    run_ngspice_cancellable_with_compat(deck, project_dir, NgspiceCompatMode::default(), cancel)
}

/// Execute `ngspice -b` with explicit KiCad `ngbehavior` compatibility mode and cooperative
/// cancellation (killing and reaping the child process promptly when `cancel` is triggered).
pub fn run_ngspice_cancellable_with_compat(
    deck: &str,
    project_dir: Option<&Path>,
    compat: NgspiceCompatMode,
    cancel: Option<&SpiceCancel>,
) -> SpiceRunOutcome {
    let fail = |msg: String| SpiceRunOutcome {
        result: Err(msg.clone()),
        combined_log: msg,
        warning: None,
        cancelled: false,
    };
    if deck.trim().is_empty() {
        return fail("No SPICE netlist loaded for this schematic.".into());
    }
    if deck
        .lines()
        .any(|l| l.trim() == "* No voltage source found for DC sweep")
    {
        return fail("No voltage source (V...) found in schematic for DC sweep.".into());
    }
    let tmp = match tempfile::Builder::new()
        .prefix("kicad-spice-")
        .tempdir_in(spice_temp_base())
    {
        Ok(t) => t,
        Err(e) => return fail(format!("Cannot create SPICE temp dir: {e}")),
    };
    let deck_path = tmp.path().join("circuit.cir");
    let checked = match safe_deck::prepare(deck, project_dir) {
        Ok(text) => text,
        Err(e) => return fail(e),
    };
    // Only the editor may add the fixed control script for multi-plot analyses.
    let plots = native_plot_analysis(deck).map(|_| batch_plot_deck(&checked));
    if let Err(e) = std::fs::write(&deck_path, plots.as_deref().unwrap_or(&checked)) {
        return fail(format!("Cannot write SPICE deck {}: {e}", deck_path.display()));
    }

    let mut cmd = match ngspice_command(tmp.path()) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    cmd.args(compat.cli_args())
        .arg("-b")
        .arg(&deck_path)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let (stdout_pipe, stderr_pipe, unguarded_child) = if let Some(tok) = cancel {
        match tok.spawn_and_register(&mut cmd) {
            Ok(Some((out, err))) => (out, err, None),
            Ok(None) => {
                return SpiceRunOutcome {
                    result: Err("SPICE simulation stopped.".into()),
                    combined_log: String::new(),
                    warning: None,
                    cancelled: true,
                };
            }
            Err(e) => return fail(format!("Failed to launch ngspice: {e}")),
        }
    } else {
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return fail(format!("Failed to launch ngspice: {e}")),
        };
        let out = child.stdout.take();
        let err = child.stderr.take();
        (out, err, Some(child))
    };

    // Drain stdout and stderr concurrently so large outputs never block the child on full pipes.
    let out_reader = stdout_pipe.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let err_reader = stderr_pipe.map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });

    let mut cancelled = false;
    let status = if let Some(tok) = cancel {
        loop {
            match tok.poll_child() {
                Ok(Some(st)) => break Some(st),
                Ok(None) => std::thread::sleep(Duration::from_millis(15)),
                Err(None) => {
                    cancelled = true;
                    break None;
                }
                Err(Some(e)) => {
                    let _ = out_reader.map(|h| h.join());
                    let _ = err_reader.map(|h| h.join());
                    return fail(format!("Failed waiting for ngspice: {e}"));
                }
            }
        }
    } else if let Some(mut child) = unguarded_child {
        match child.wait() {
            Ok(st) => Some(st),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = out_reader.map(|h| h.join());
                let _ = err_reader.map(|h| h.join());
                return fail(format!("Failed waiting for ngspice: {e}"));
            }
        }
    } else {
        None
    };

    let stdout_bytes = out_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    let stderr_bytes = err_reader.and_then(|h| h.join().ok()).unwrap_or_default();
    let stdout = String::from_utf8_lossy(&stdout_bytes).into_owned();
    let stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();
    let combined_log = combine_ngspice_logs(&stdout, &stderr);

    if cancelled {
        return SpiceRunOutcome {
            result: Err("SPICE simulation stopped.".into()),
            combined_log,
            warning: None,
            cancelled: true,
        };
    }
    let Some(status) = status else {
        return fail("ngspice terminated unexpectedly.".into());
    };
    if !status.success() {
        return SpiceRunOutcome {
            result: Err(format!("ngspice exited with {status}: {stderr}")),
            combined_log,
            warning: None,
            cancelled: false,
        };
    }
    let parsed = if plots.is_some() {
        parse_batch_plots(&stdout)
    } else {
        parse_ngspice_output_with_context(&stdout, Some(deck), Some(&stderr))
    };
    let warning = empty_run_warning(deck, &parsed, &stderr);
    SpiceRunOutcome {
        result: Ok(parsed),
        combined_log,
        warning,
        cancelled: false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpiceSimAction {
    Close,
    SetAnalysis(SpiceAnalysis),
    EditAnalysis,
    EditUserSignals,
    StartProbe,
    StartTune,
    RunSimulation,
    StopSimulation,
    ToggleTrace(usize),
    ToggleSmithChart,
}

/// Convert a KiCad schematic net name to a SPICE node name matching KiCad 17.4
/// `NETLIST_EXPORTER_SPICE::ConvertToSpiceMarkup` (`netlist_exporter_spice.cpp:264-325`):
/// - Unescapes `{slash}` etc. via `crate::engine::net_shown` while recording `literal_slash`
///   from the final path segment (so `/A{slash}GND` and `/GND{slash}GND` are not collapsed).
/// - Strips KiCad markup (`~{...}` -> `~...`, `_{...}`/`^{...}` -> `...`).
/// - Replaces ngspice-disallowed chars (`%`, `(`, `)`, `,`, `[`, `]`, `<`, `>`, `~`, whitespace) with `_`.
/// - Collapses subsheet ground (`/CH/GND` -> `GND`, `/CH/0` -> `0`) unless `literal_slash` or `//GND`.
/// - Replaces leading `//` with `/root/` so ngspice does not treat it as an inline comment.
pub fn convert_to_spice_markup(net_name: &str) -> String {
    let literal_slash = crate::engine::net_shown(net_name.rsplit('/').next().unwrap_or(net_name))
        .contains('/');
    let unescaped = crate::engine::net_shown(net_name);
    let mut flat = String::with_capacity(unescaped.len());
    let chars: Vec<char> = unescaped.chars().collect();
    let mut i = 0;
    let mut markup_depth = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if (ch == '~' || ch == '_' || ch == '^') && chars.get(i + 1) == Some(&'{') {
            if ch == '~' {
                flat.push('~');
            }
            markup_depth += 1;
            i += 2;
            continue;
        }
        if ch == '}' && markup_depth > 0 {
            markup_depth -= 1;
            i += 1;
            continue;
        }
        flat.push(ch);
        i += 1;
    }
    let mut out: String = flat
        .chars()
        .map(|c| {
            if c.is_whitespace() || matches!(c, '%' | '(' | ')' | ',' | '[' | ']' | '<' | '>' | '~') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let local = out.rsplit('/').next().unwrap_or(&out).to_string();
    if !literal_slash
        && (local == "0" || local.eq_ignore_ascii_case("gnd"))
        && !out.ends_with(&format!("//{local}"))
    {
        out = local;
    }
    if let Some(rest) = out.strip_prefix("//") {
        out = format!("/root/{rest}");
    }
    out
}

/// Format a schematic net name as a SPICE voltage probe (`V(<node>)`), matching KiCad
/// `NETLIST_EXPORTER_SPICE::ConvertToSpiceMarkup` and refusing ground reference nodes (`0`/`GND`).
pub fn format_spice_voltage_probe(net_name: &str) -> Result<String, String> {
    let trimmed = net_name.trim();
    if trimmed.is_empty() {
        return Err("Clicked item has no net name to probe.".into());
    }
    let node = convert_to_spice_markup(trimmed);
    if node == "0" || node.eq_ignore_ascii_case("gnd") {
        return Err("Cannot probe ground reference node (0 / GND).".into());
    }
    Ok(format!("V({node})"))
}

/// Branch-only callers have no terminal to disambiguate a transistor.
pub fn format_spice_current_probe(refdes: &str) -> Result<String, String> {
    current_branch(refdes.trim(), None)
}

fn current_branch(device: &str, pin: Option<&str>) -> Result<String, String> {
    if device.is_empty() || device.ends_with('?') || device.starts_with('#')
        || device.contains(['(', ')', ',', ';', ':']) || device.chars().any(char::is_whitespace)
    {
        return Err(format!("Cannot probe current on '{device}'."));
    }
    let kind = device.as_bytes()[0].to_ascii_lowercase();
    if matches!(kind, b'r' | b'c' | b'l' | b'v' | b'i' | b'd' | b'b') {
        return Ok(format!("I({device})"));
    }
    let pin = pin.ok_or_else(|| format!("Select a model pin on {device} to measure current."))?;
    if pin.is_empty() || !pin.chars().all(|c| c.is_ascii_alphanumeric() || "_+-./".contains(c)) {
        return Err(format!("Invalid SPICE terminal '{pin}' on {device}."));
    }
    let terminal = pin.to_ascii_lowercase();
    let suffix = match (kind, terminal.as_str()) {
        (b'q', "1" | "c") => "c",
        (b'q', "2" | "b") => "b",
        (b'q', "3" | "e") => "e",
        (b'm' | b'j' | b'z', "1" | "d") => "d",
        (b'm' | b'j' | b'z', "2" | "g") => "g",
        (b'm' | b'j' | b'z', "3" | "s") => "s",
        (b'm', "4" | "b" | "b_tj") => "b_tj",
        _ => &terminal,
    };
    Ok(format!("I({device}:{suffix})"))
}

/// Map the physical pin to the model terminal before ngspice exposes its branch
/// via .probe alli. The schematic pin order can differ from the model order.
pub fn current_probe_for_pin(deck: &str, reference: &str, number: &str, mapping: &str) -> Result<String, String> {
    let mut terminals = mapping.split_whitespace().filter_map(|pair| {
        let (pin, terminal) = pair.split_once('=')?;
        (pin == number).then_some(terminal)
    });
    let pin = match terminals.next() {
        Some(first) if terminals.any(|other| !other.eq_ignore_ascii_case(first)) =>
            return Err(format!("Pin {number} on {reference} connects to multiple model terminals.")),
        Some(first) => first,
        None if mapping.trim().is_empty() => number,
        None => return Err(format!("Pin {number} on {reference} has no simulation connection.")),
    };
    if deck.trim().is_empty() {
        // Keep the schematic reference until the first deck determines its prefix.
        if mapping.split_whitespace().count() > 2 || format_spice_current_probe(reference).is_err() {
            current_branch("X", Some(pin))?;
            return Ok(format!("I({reference}:{pin})"));
        }
        return format_spice_current_probe(reference);
    }
    resolve_current_probe_in_deck(deck, &format!("{reference}:{pin}"))
}

/// Resolve a schematic symbol reference against top-level devices in an exported SPICE deck
/// (skipping `.subckt ... .ends` and `.control ... .endc`) per `SPICE_GENERATOR::ItemName`
/// (`spice_generator.cpp:138-144`). Checks all SPICE device prefixes (including `X`/`Q`/`M`/`U`)
/// so a subcircuit `XD1` is never misprobed as `I(D1)` and ambiguous matches like `XD1` + `RD1`
/// are refused cleanly.
pub fn resolve_current_probe_in_deck(deck: &str, refdes: &str) -> Result<String, String> {
    let (trimmed, pin) = refdes.trim().split_once(':')
        .map_or((refdes.trim(), None), |(r, p)| (r, Some(p)));
    if trimmed.is_empty() || trimmed.ends_with('?') || trimmed.starts_with('#') {
        return Err(format!("Cannot probe current on '{trimmed}'."));
    }
    if deck.trim().is_empty() {
        return current_branch(trimmed, pin);
    }
    let mut subckt_depth = 0usize;
    let mut control_depth = 0usize;
    let mut two_terminal = Vec::new();
    let mut exact: Vec<String> = Vec::new();
    let mut prefixed: Vec<String> = Vec::new();
    for (line_idx, raw_line) in deck.lines().enumerate() {
        let line = raw_line.trim();
        if line_idx == 0 && !line.starts_with('*') && !line.starts_with('.') {
            continue;
        }
        if line.is_empty() || line.starts_with('*') || line.starts_with(';') || line.starts_with('+') {
            continue;
        }
        if line.starts_with('.') {
            if let Some(tok) = first_spice_token(line) {
                match tok.as_str() {
                    ".subckt" => subckt_depth += 1,
                    ".ends" => subckt_depth = subckt_depth.saturating_sub(1),
                    ".control" => control_depth += 1,
                    ".endc" => control_depth = control_depth.saturating_sub(1),
                    _ => {}
                }
            }
            continue;
        }
        if subckt_depth > 0 || control_depth > 0 {
            continue;
        }
        let Some(tok0) = line.split_whitespace().next() else {
            continue;
        };
        if tok0.starts_with(['X', 'x']) && strip_spice_inline_comment(line).split_whitespace()
            .take_while(|word| !word.contains('=') && !word.eq_ignore_ascii_case("params:")).count() == 4
        {
            two_terminal.push(tok0);
        }
        if tok0.eq_ignore_ascii_case(trimmed) {
            if !exact.iter().any(|e| e.eq_ignore_ascii_case(tok0)) {
                exact.push(tok0.to_string());
            }
        } else if tok0.len() == trimmed.len() + 1
            && tok0.as_bytes()[0].is_ascii_alphabetic()
            && tok0[1..].eq_ignore_ascii_case(trimmed)
        {
            if !prefixed.iter().any(|e| e.eq_ignore_ascii_case(tok0)) {
                prefixed.push(tok0.to_string());
            }
        }
    }
    let resolved = if exact.len() == 1 {
        exact.remove(0)
    } else if exact.len() > 1 {
        return Err(format!(
            "Ambiguous SPICE devices for {trimmed} ({}); add the exact signal in User-Defined Signals.",
            exact.join(", ")
        ));
    } else if prefixed.len() == 1 {
        prefixed.remove(0)
    } else if prefixed.len() > 1 {
        return Err(format!(
            "Ambiguous SPICE devices for {trimmed} ({}); add the exact signal in User-Defined Signals.",
            prefixed.join(", ")
        ));
    } else {
        return Err(format!(
            "No SPICE device found for {trimmed} in the exported netlist (run the simulation again if this part was just added)."
        ));
    };
    // Two-terminal subcircuits have a single branch even when their pins are named.
    if two_terminal.iter().any(|name| name.eq_ignore_ascii_case(&resolved)) {
        return Ok(format!("I({resolved})"));
    }
    current_branch(&resolved, pin)
}

/// Parse and validate a `;`-separated (or newline-separated) list of SPICE user-defined signal
/// expressions (`eeschema.Simulation.editUserDefinedSignals`, e.g. `V(out)-V(in); V(a)*2`).
///
/// Rejects unbalanced parentheses, SPICE control directives starting with `.`, and duplicate
/// expressions (case-insensitive). Empty input clears all user-defined signals.
pub fn parse_user_defined_signals(raw: &str) -> Result<Vec<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut out: Vec<String> = Vec::new();
    for piece in trimmed.split([';', '\n', '\r']) {
        let expr = piece.trim();
        if expr.is_empty() {
            continue;
        }
        if expr.starts_with('.') {
            return Err(format!(
                "Signal expression '{expr}' cannot start with '.' (use Edit Analysis for SPICE directives)."
            ));
        }
        let mut depth: i32 = 0;
        for ch in expr.chars() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth < 0 {
                        return Err(format!("Unmatched ')' in signal expression '{expr}'."));
                    }
                }
                _ => {}
            }
        }
        if depth != 0 {
            return Err(format!("Unclosed '(' in signal expression '{expr}'."));
        }
        if out.iter().any(|s| s.eq_ignore_ascii_case(expr)) {
            return Err(format!("Duplicate user-defined signal '{expr}'."));
        }
        out.push(expr.to_string());
    }
    Ok(out)
}

/// Tokenize a single SPICE analysis command line, keeping `{...}` and `'...'` parameter
/// expressions (which may contain spaces, e.g. `'2 * tstop'`) intact as single tokens.
fn tokenize_spice_command(line: &str) -> Result<Vec<String>, String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut brace_depth = 0usize;
    let mut in_quote = false;
    for ch in line.chars() {
        if in_quote {
            cur.push(ch);
            if ch == '\'' {
                in_quote = false;
            }
        } else if brace_depth > 0 {
            cur.push(ch);
            if ch == '{' {
                brace_depth += 1;
            } else if ch == '}' {
                brace_depth -= 1;
            }
        } else if ch.is_whitespace() {
            if !cur.is_empty() {
                tokens.push(std::mem::take(&mut cur));
            }
        } else {
            if ch == '\'' {
                in_quote = true;
            } else if ch == '{' {
                brace_depth += 1;
            }
            cur.push(ch);
        }
    }
    if in_quote {
        return Err("Unclosed single-quoted SPICE expression (').".into());
    }
    if brace_depth > 0 {
        return Err("Unclosed brace SPICE expression ({...}).".into());
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    Ok(tokens)
}

fn is_spice_expr_token(tok: &str) -> bool {
    let t = tok.trim();
    ((t.starts_with('{') && t.ends_with('}')) || (t.starts_with('\'') && t.ends_with('\'')))
        && t.len() > 2
        && !t[1..t.len() - 1].trim().is_empty()
}

/// Parse a SPICE numeric argument or `{...}` / `'...'` expression: returns `Ok(Some(val))` for a
/// literal number, `Ok(None)` for a parameter expression, or `Err(())` for invalid syntax.
fn parse_spice_arg_or_expr(tok: &str) -> Result<Option<f64>, ()> {
    if is_spice_expr_token(tok) {
        return Ok(None);
    }
    parse_spice_value(tok).map(Some).ok_or(())
}

fn uses_milli_m_suffix(tok: &str) -> bool {
    let lower = tok.trim().to_ascii_lowercase();
    lower.ends_with('m') && !lower.ends_with("meg") && !lower.ends_with("ohm")
}

/// Hint when a rejected numeric argument ends with bare `a`/`A` (e.g. `1A`, `0.5A`): in ngspice
/// `a` is the `atto` (1e-18) prefix, not amperes, so accepting it as 1 A silently produces wrong
/// sweeps.
fn atto_amp_hint(tok: &str) -> &'static str {
    let t = tok.trim();
    if t.len() >= 2
        && t.as_bytes()[t.len() - 1].eq_ignore_ascii_case(&b'a')
        && (t.as_bytes()[t.len() - 2].is_ascii_digit() || t.as_bytes()[t.len() - 2] == b'.')
    {
        " (in SPICE 'A' means atto, 1e-18; leave the unit off for amps)"
    } else {
        ""
    }
}

/// Validate and normalize a SPICE analysis command and optional `.option` line entered in
/// `eeschema.Simulation.simAnalysisProperties` (`DIALOG_SIM_COMMAND`).
///
/// Supports `.op`, `.tran <tstep> <tstop> [tstart [tmax]] [uic]`,
/// `.ac <dec|oct|lin> <pts> <fstart> <fstop>`, and
/// `.dc <src1> <start1> <stop1> <step1> [<src2> <start2> <stop2> <step2>]`,
/// including `{...}` and `'...'` parameter expressions.
pub fn parse_sim_analysis_command(
    cmd_text: &str,
    options_text: &str,
) -> Result<(SpiceAnalysis, String), String> {
    let raw_cmd_full = cmd_text.trim();
    if raw_cmd_full.is_empty() {
        return Err(
            "Enter a SPICE analysis command (e.g. .tran 10u 1m, .ac dec 20 10 1Meg, .dc V1 0 5 0.1, or .op)."
                .into(),
        );
    }
    if raw_cmd_full.contains('\n') || raw_cmd_full.contains('\r') {
        return Err("Enter a single analysis command line here; put .option parameters in Options.".into());
    }
    let raw_cmd = strip_spice_inline_comment(raw_cmd_full).trim();
    if raw_cmd.is_empty() {
        return Err(
            "Enter a SPICE analysis command (e.g. .tran 10u 1m, .ac dec 20 10 1Meg, .dc V1 0 5 0.1, or .op)."
                .into(),
        );
    }
    let tokens = tokenize_spice_command(raw_cmd)?;
    if tokens.is_empty() {
        return Err("Enter a SPICE analysis command.".into());
    }
    let head = tokens[0].to_ascii_lowercase();
    let (mode, norm_cmd) = match head.as_str() {
        ".op" => {
            if tokens.len() != 1 {
                return Err("Operating point (.op) takes no parameters.".into());
            }
            (SpiceAnalysis::OperatingPoint, ".op".to_string())
        }
        ".tran" => {
            let has_uic = tokens
                .last()
                .is_some_and(|t| t.eq_ignore_ascii_case("uic"));
            let end = if has_uic { tokens.len() - 1 } else { tokens.len() };
            let args = &tokens[1..end];
            if !(2..=4).contains(&args.len()) {
                return Err("Expected: .tran <tstep> <tstop> [tstart [tmax]] [uic]".into());
            }
            let tstep = parse_spice_arg_or_expr(&args[0])
                .map_err(|_| format!("Invalid transient time step '{}': must be > 0.", args[0]))?;
            if tstep.is_some_and(|v| v <= 0.0) {
                return Err(format!("Invalid transient time step '{}': must be > 0.", args[0]));
            }
            let tstop = parse_spice_arg_or_expr(&args[1])
                .map_err(|_| format!("Invalid transient stop time '{}': must be > 0.", args[1]))?;
            if tstop.is_some_and(|v| v <= 0.0) {
                return Err(format!("Invalid transient stop time '{}': must be > 0.", args[1]));
            }
            if let Some(ts_tok) = args.get(2) {
                let tstart = parse_spice_arg_or_expr(ts_tok)
                    .map_err(|_| format!("Invalid transient start time '{ts_tok}': must be >= 0."))?;
                if tstart.is_some_and(|v| v < 0.0) {
                    return Err(format!("Invalid transient start time '{ts_tok}': must be >= 0."));
                }
                if let (Some(ts), Some(te)) = (tstart, tstop)
                    && ts >= te
                {
                    return Err("Transient start time must be less than stop time.".into());
                }
            }
            if let Some(tm_tok) = args.get(3) {
                let tmax = parse_spice_arg_or_expr(tm_tok)
                    .map_err(|_| format!("Invalid transient max step '{tm_tok}': must be > 0."))?;
                if tmax.is_some_and(|v| v <= 0.0) {
                    return Err(format!("Invalid transient max step '{tm_tok}': must be > 0."));
                }
            }
            let mut parts: Vec<String> = Vec::with_capacity(tokens.len());
            parts.push(".tran".into());
            parts.extend(args.iter().cloned());
            if has_uic {
                parts.push("uic".into());
            }
            (SpiceAnalysis::Transient, parts.join(" "))
        }
        ".ac" => {
            if tokens.len() != 5 {
                return Err("Expected: .ac <dec|oct|lin> <points> <fstart> <fstop>".into());
            }
            let scale = tokens[1].to_ascii_lowercase();
            if !matches!(scale.as_str(), "dec" | "oct" | "lin") {
                return Err(format!("Invalid AC scale '{}': use dec, oct, or lin.", tokens[1]));
            }
            if !is_spice_expr_token(&tokens[2]) {
                let pts: Option<u64> = tokens[2].parse().ok().filter(|&n| n >= 1);
                if pts.is_none() {
                    return Err(format!(
                        "Invalid AC point count '{}': must be a positive integer.",
                        tokens[2]
                    ));
                }
            }
            let fstart = parse_spice_arg_or_expr(&tokens[3])
                .map_err(|_| format!("Invalid AC start frequency '{}': must be > 0.", tokens[3]))?;
            if fstart.is_some_and(|v| v <= 0.0) {
                return Err(format!("Invalid AC start frequency '{}': must be > 0.", tokens[3]));
            }
            let fstop = parse_spice_arg_or_expr(&tokens[4])
                .map_err(|_| format!("Invalid AC stop frequency '{}': must be > 0.", tokens[4]))?;
            if fstop.is_some_and(|v| v <= 0.0) {
                return Err(format!("Invalid AC stop frequency '{}': must be > 0.", tokens[4]));
            }
            if let (Some(fs), Some(fe)) = (fstart, fstop)
                && fe < fs
            {
                let hint = if uses_milli_m_suffix(&tokens[3]) || uses_milli_m_suffix(&tokens[4]) {
                    " (in SPICE 'M' means milli; use 'Meg' for mega)"
                } else {
                    ""
                };
                return Err(format!(
                    "AC stop frequency must be >= start frequency{hint}."
                ));
            }
            (
                SpiceAnalysis::AcSweep,
                format!(".ac {scale} {} {} {}", tokens[2], tokens[3], tokens[4]),
            )
        }
        ".dc" => {
            if tokens.len() != 5 && tokens.len() != 9 {
                return Err(
                    "Expected: .dc <source> <start> <stop> <step> [<source2> <start2> <stop2> <step2>]"
                        .into(),
                );
            }
            let check_sweep = |chunk: &[String], label: &str| -> Result<(), String> {
                let src = &chunk[0];
                if src.is_empty()
                    || !src
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
                {
                    return Err(format!("Invalid DC {label} source name '{src}'."));
                }
                let start = parse_spice_arg_or_expr(&chunk[1]).map_err(|_| {
                    format!(
                        "Invalid DC {label} start '{}'{}",
                        chunk[1],
                        atto_amp_hint(&chunk[1])
                    )
                })?;
                let stop = parse_spice_arg_or_expr(&chunk[2]).map_err(|_| {
                    format!(
                        "Invalid DC {label} stop '{}'{}",
                        chunk[2],
                        atto_amp_hint(&chunk[2])
                    )
                })?;
                let step = parse_spice_arg_or_expr(&chunk[3]).map_err(|_| {
                    format!(
                        "Invalid DC {label} step '{}': must be non-zero{}",
                        chunk[3],
                        atto_amp_hint(&chunk[3])
                    )
                })?;
                if step.is_some_and(|v| v == 0.0) {
                    return Err(format!("Invalid DC {label} step '{}': must be non-zero.", chunk[3]));
                }
                if let (Some(a), Some(b), Some(d)) = (start, stop, step)
                    && ((b > a && d < 0.0) || (b < a && d > 0.0))
                {
                    return Err(format!(
                        "DC {label} step sign must match start → stop direction."
                    ));
                }
                Ok(())
            };
            check_sweep(&tokens[1..5], "sweep")?;
            if tokens.len() == 9 {
                check_sweep(&tokens[5..9], "secondary sweep")?;
                if tokens[1].eq_ignore_ascii_case(&tokens[5]) {
                    return Err("Source 1 and Source 2 must be different.".into());
                }
            }
            let mut parts: Vec<String> = Vec::with_capacity(tokens.len());
            parts.push(".dc".into());
            parts.extend(tokens[1..].iter().cloned());
            (SpiceAnalysis::DcSweep, parts.join(" "))
        }
        ".sp" => {
            if tokens.len() != 5
                && !(tokens.len() == 6 && matches!(tokens[5].as_str(), "0" | "1"))
            {
                return Err("Expected: .sp <dec|oct|lin> <points> <fstart> <fstop> [0|1]".into());
            }
            let scale = tokens[1].to_ascii_lowercase();
            if !matches!(scale.as_str(), "dec" | "oct" | "lin") {
                return Err(format!("Invalid S-parameter scale '{}': use dec, oct, or lin.", tokens[1]));
            }
            if !is_spice_expr_token(&tokens[2]) {
                let pts: Option<u64> = tokens[2].parse().ok().filter(|&n| n >= 1);
                if pts.is_none() {
                    return Err(format!(
                        "Invalid S-parameter point count '{}': must be a positive integer.",
                        tokens[2]
                    ));
                }
            }
            let fstart = parse_spice_arg_or_expr(&tokens[3])
                .map_err(|_| format!("Invalid S-parameter start frequency '{}': must be > 0.", tokens[3]))?;
            if fstart.is_some_and(|v| v <= 0.0) {
                return Err(format!("Invalid S-parameter start frequency '{}': must be > 0.", tokens[3]));
            }
            let fstop = parse_spice_arg_or_expr(&tokens[4])
                .map_err(|_| format!("Invalid S-parameter stop frequency '{}': must be > 0.", tokens[4]))?;
            if fstop.is_some_and(|v| v <= 0.0) {
                return Err(format!("Invalid S-parameter stop frequency '{}': must be > 0.", tokens[4]));
            }
            if let (Some(fs), Some(fe)) = (fstart, fstop)
                && fs >= fe
            {
                return Err("S-parameter start frequency must be less than stop frequency.".into());
            }
            let mut norm = format!(".sp {scale} {} {} {}", tokens[2], tokens[3], tokens[4]);
            if tokens.len() == 6 {
                norm.push(' ');
                norm.push_str(&tokens[5]);
            }
            (SpiceAnalysis::AcSweep, norm)
        }
        other => {
            let kind = analyses::Kind::from_token(other)
                .ok_or("Choose .op, .tran, .ac, .dc, .sp, .noise, .sens, .disto, .pz or .tf.")?;
            kind.validate(&tokens[1..])?;
            (SpiceAnalysis::Batch(kind), raw_cmd.to_owned())
        }
    };

    let raw_opts = options_text.trim();
    if raw_opts.is_empty() {
        return Ok((mode, norm_cmd));
    }
    if raw_opts.contains('\n') || raw_opts.contains('\r') {
        return Err("Options must be a single line (e.g. reltol=0.01 method=gear).".into());
    }
    let opt_line = if raw_opts.starts_with('.') {
        let first = raw_opts.split_whitespace().next().unwrap_or("");
        if !first.eq_ignore_ascii_case(".option") && !first.eq_ignore_ascii_case(".options") {
            return Err("Options line may only contain .option / .options parameters.".into());
        }
        let rest = raw_opts[first.len()..].trim();
        if rest.is_empty() {
            return Err("Enter at least one option after .option (or leave Options blank).".into());
        }
        format!(".option {rest}")
    } else {
        format!(".option {raw_opts}")
    };
    Ok((mode, format!("{norm_cmd}\n{opt_line}")))
}

/// Match KiCad's `looksLikePower` (`simulator_frame_ui.cpp:1987-2005,2064-2074`):
/// a registered user-defined signal containing `:POWER` or all three of `*`, `V(`, and `I(`
/// (case-insensitively) is classified as `SPT_POWER` (`0x0010`) when saving fresh workbook traces.
fn looks_like_power_signal(sig: &str, user_defined_signals: &[String]) -> bool {
    if !is_registered_user_signal(sig, user_defined_signals) {
        return false;
    }
    let upper = waveform_base_signal_name(sig).to_ascii_uppercase();
    upper.contains(":POWER")
        || (upper.contains('*') && upper.contains("V(") && upper.contains("I("))
}

/// Split a signal expression on top-level `+`/`-` outside `(...)` and quotes.
/// Returns `None` if any non-additive operator (`*`, `/`, `^`, `<`, `>`, `=`) appears at depth 0,
/// or if parentheses/quotes are unbalanced.
fn split_top_level_additive_terms(sig: &str) -> Option<Vec<&str>> {
    let base = waveform_base_signal_name(sig).trim();
    if base.is_empty() {
        return None;
    }
    let mut terms = Vec::new();
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    let mut start = 0usize;
    for (idx, ch) in base.char_indices() {
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
            }
            '*' | '/' | '^' | '<' | '>' | '=' if depth == 0 => return None,
            '+' | '-' if depth == 0 => {
                let piece = base[start..idx].trim();
                if !piece.is_empty() {
                    terms.push(piece);
                }
                start = idx + ch.len_utf8();
            }
            _ => {}
        }
    }
    if depth != 0 || in_quote.is_some() {
        return None;
    }
    let tail = base[start..].trim();
    if !tail.is_empty() {
        terms.push(tail);
    }
    (!terms.is_empty()).then_some(terms)
}

fn is_single_wrapped_call(term: &str, prefix_lower: &str) -> bool {
    let l = term.trim().to_ascii_lowercase();
    if !l.starts_with(prefix_lower) || !l.ends_with(')') {
        return false;
    }
    let mut depth = 0usize;
    let mut in_quote: Option<char> = None;
    for (idx, ch) in l.char_indices() {
        if let Some(q) = in_quote {
            if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => in_quote = Some(ch),
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 && idx + ch.len_utf8() < l.len() {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

fn is_single_current_term(term: &str) -> bool {
    let t = term.trim();
    let l = t.to_ascii_lowercase();
    if is_single_wrapped_call(t, "i(") || (l.ends_with("#branch") && !l.contains('(')) {
        return true;
    }
    if let Some(rest) = l.strip_prefix('@')
        && let Some(bracket) = rest.rfind('[')
        && let Some(param) = rest[bracket + 1..].strip_suffix(']')
    {
        return matches!(param, "i" | "id" | "is" | "ig" | "ib" | "ic" | "ie");
    }
    false
}

fn is_single_voltage_term(term: &str) -> bool {
    is_single_wrapped_call(term, "v(")
}

/// True when a SPICE waveform name represents a branch/device current (rendered dotted when
/// `dotted_secondary` is enabled, matching KiCad's `SPT_CURRENT` style).
pub fn is_current_trace(name: &str) -> bool {
    split_top_level_additive_terms(name)
        .is_some_and(|terms| terms.iter().all(|t| is_single_current_term(t)))
}

/// Compute the next `hover_x_frac` update for `eeschema.Simulator.toggleTrackCursor`.
///
/// - Returns `Some(None)` when the pointer moves outside `[x0, x0 + pw]` and a hover was active
///   (hiding the crosshair instead of clamping it to an edge).
/// - Returns `Some(Some(frac))` when inside the plot and the screen-space delta is at least 0.5 px
///   (`|prev - frac| * pw >= 0.5 * (view_x1 - view_x0)`), avoiding the high-zoom freeze where a
///   fixed full-range epsilon spans the entire visible window.
/// - Returns `None` when no state change / repaint is needed.
pub fn track_cursor_hover_update(
    mx: f64,
    x0: f64,
    pw: f64,
    view_x0: f64,
    view_x1: f64,
    prev: Option<f64>,
) -> Option<Option<f64>> {
    if pw <= 0.0 || mx < x0 || mx > x0 + pw {
        return prev.map(|_| None);
    }
    let u = ((mx - x0) / pw).clamp(0.0, 1.0);
    let frac = from_view(u, view_x0, view_x1);
    let span = (view_x1 - view_x0).max(1e-12);
    let changed = match prev {
        None => true,
        Some(p) => (p - frac).abs() * pw >= 0.5 * span,
    };
    changed.then_some(Some(frac))
}

fn track_x_unit(x_label: &str, is_bode: bool) -> &'static str {
    if is_bode {
        return " Hz";
    }
    match x_label.trim().to_ascii_lowercase().as_str() {
        "frequency" => " Hz",
        "time" => "s",
        "v-sweep" => "V",
        "i-sweep" => "A",
        "temp-sweep" => "°C",
        _ => "",
    }
}

fn track_signal_unit(name: &str) -> &'static str {
    let Some(terms) = split_top_level_additive_terms(name) else {
        return "";
    };
    if terms.iter().all(|t| is_single_current_term(t)) {
        "A"
    } else if terms.iter().all(|t| is_single_voltage_term(t)) {
        "V"
    } else {
        ""
    }
}

/// Format one trace entry for the live Track Cursor readout strip.
pub fn format_track_cursor_signal(
    sig: &CursorSignalReadout,
    is_bode: bool,
    show_phase: bool,
) -> String {
    if is_bode {
        if show_phase && let Some(p1) = sig.phase1_deg {
            format!("{}: {:.2} dB / {:.1}°", sig.name, sig.y1, p1)
        } else {
            format!("{}: {:.2} dB", sig.name, sig.y1)
        }
    } else {
        let unit = track_signal_unit(&sig.name);
        format!("{}: {}{unit}", sig.name, fmt_eng(sig.y1))
    }
}

/// Format the complete single-line Track Cursor readout (`X` + every visible trace, including
/// traces whose dot is vertically clipped out of the zoomed Y window).
pub fn format_track_cursor_readout(ro: &CursorReadout, show_phase: bool, x_step: f64) -> String {
    let x_unit = track_x_unit(&ro.x_label, ro.is_bode);
    let mut parts = Vec::with_capacity(ro.signals.len() + 1);
    parts.push(format!("Track {}: {}{x_unit}", ro.x_label, fmt_eng_to(ro.x1, x_step)));
    for sig in &ro.signals {
        parts.push(format_track_cursor_signal(sig, ro.is_bode, show_phase));
    }
    parts.join("   |   ")
}

pub type SpiceSimCallback = Rc<dyn Fn(SpiceSimAction, &mut Window, &mut App)>;

fn render_waveform_plot(
    waveforms: Vec<SpiceWaveform>,
    ui: Rc<RefCell<SpicePlotUi>>,
    theme: &Theme,
) -> impl IntoElement {
    let theme_bg = theme.canvas_bg();
    let theme_grid = theme.line();
    let c1_color = theme.accent();
    let c2_color = theme.warn();
    let ui_paint = ui.clone();
    let ui_left = ui.clone();
    let ui_right = ui.clone();
    let ui_wheel = ui.clone();

    div()
        .w_full()
        .h(px(240.0))
        .cursor_crosshair()
        .on_scroll_wheel(move |ev: &ScrollWheelEvent, window, cx| {
            // The dialog around it is not to scroll as well.
            cx.stop_propagation();
            let mut st = ui_wheel.borrow_mut();
            let (dx, raw_dy) = match ev.delta {
                ScrollDelta::Pixels(p) => (f32::from(p.x) as f64, f32::from(p.y) as f64),
                ScrollDelta::Lines(l) => ((l.x as f64) * 24.0, (l.y as f64) * 24.0),
            };
            let dy = scroll_zoom_delta(dx, raw_dy, ev.modifiers.shift);
            if dy.abs() < 1e-6 {
                return;
            }
            if st.smith_mode {
                if let (Some((x0, pw)), Some((y0, ph))) = (st.plot_x_range, st.plot_y_range) {
                    let view = SmithView::fit(x0, y0, pw, ph, st.smith_zoom, st.smith_pan.0, st.smith_pan.1);
                    let factor = if dy > 0.0 { 1.15 } else { 1.0 / 1.15 };
                    let new_zoom = (st.smith_zoom * factor).clamp(1.0, 50.0);
                    if (new_zoom - st.smith_zoom).abs() > 1e-6 || (new_zoom <= 1.0 + 1e-6 && st.smith_pan != (0.0, 0.0)) {
                        let mx = f32::from(ev.position.x) as f64;
                        let my = f32::from(ev.position.y) as f64;
                        st.smith_pan = view.zoom_about_point(mx, my, new_zoom);
                        st.smith_zoom = new_zoom;
                        window.refresh();
                    }
                }
                return;
            }
            let changed = if ev.modifiers.shift {
                let anchor_y = st
                    .plot_y_range
                    .map(|(y0, ph)| 1.0 - ((f32::from(ev.position.y) as f64 - y0) / ph.max(1.0)).clamp(0.0, 1.0))
                    .unwrap_or(0.5);
                st.apply_scroll_zoom_y_at(anchor_y, dy, std::time::Instant::now())
            } else {
                let anchor = st
                    .plot_x_range
                    .map(|(x0, pw)| ((f32::from(ev.position.x) as f64 - x0) / pw.max(1.0)).clamp(0.0, 1.0))
                    .unwrap_or(0.5);
                st.apply_scroll_zoom_x_at(anchor, dy, std::time::Instant::now())
            };
            if changed {
                window.refresh();
            }
        })
        .id("spice-plot-canvas")
        .on_hover({
            let ui_leave = ui.clone();
            move |&hovered, window, _| {
                if !hovered {
                    let mut st = ui_leave.borrow_mut();
                    if st.hover_x_frac.take().is_some() {
                        window.refresh();
                    }
                }
            }
        })
        .on_mouse_move({
            let ui_move = ui.clone();
            move |ev, window, _| {
                let mut st = ui_move.borrow_mut();
                if st.track_cursor
                    && let Some((x0, pw)) = st.plot_x_range
                {
                    let mx = f32::from(ev.position.x) as f64;
                    let my = f32::from(ev.position.y) as f64;
                    let outside_y = st
                        .plot_y_range
                        .is_some_and(|(y0, ph)| my < y0 || my > y0 + ph);
                    let probe_mx = if outside_y { x0 - 1.0 } else { mx };
                    if let Some(next) = track_cursor_hover_update(
                        probe_mx,
                        x0,
                        pw,
                        st.view_x0,
                        st.view_x1,
                        st.hover_x_frac,
                    ) {
                        st.hover_x_frac = next;
                        window.refresh();
                    }
                }
            }
        })
        .on_mouse_down(MouseButton::Left, move |ev, window, _| {
            let mut st = ui_left.borrow_mut();
            if let Some((x0, pw)) = st.plot_x_range {
                let mx = f32::from(ev.position.x) as f64;
                let frac = from_view(((mx - x0) / pw.max(1.0)).clamp(0.0, 1.0), st.view_x0, st.view_x1);
                st.cursors_enabled = true;
                if ev.modifiers.shift || st.active_cursor == 1 {
                    st.c2_frac = frac;
                } else {
                    st.c1_frac = frac;
                }
                window.refresh();
            }
        })
        .on_mouse_down(MouseButton::Right, move |ev, window, _| {
            let mut st = ui_right.borrow_mut();
            if let Some((x0, pw)) = st.plot_x_range {
                let mx = f32::from(ev.position.x) as f64;
                let frac = from_view(((mx - x0) / pw.max(1.0)).clamp(0.0, 1.0), st.view_x0, st.view_x1);
                st.cursors_enabled = true;
                st.c2_frac = frac;
                window.refresh();
            }
        })
        .child(
            canvas(
                |_, _, _| (),
                move |bounds: Bounds<Pixels>, _, window: &mut Window, _cx| {
                    window.with_content_mask(Some(ContentMask { bounds }), |w| {
                        let bx = f32::from(bounds.origin.x) as f64;
                        let by = f32::from(bounds.origin.y) as f64;
                        let bw = f32::from(bounds.size.width) as f64;
                        let bh = f32::from(bounds.size.height) as f64;
                        let pad_l = 16.0;
                        let pad_r = 16.0;
                        let pad_t = 12.0;
                        let pad_b = 16.0;
                        let pw = (bw - pad_l - pad_r).max(1.0);
                        let ph = (bh - pad_t - pad_b).max(1.0);

                        let (
                            cursors_enabled,
                            c1_frac,
                            c2_frac,
                            show_phase,
                            dotted_secondary,
                            dark_mode_plots,
                            view_x0,
                            view_x1,
                            view_y0,
                            view_y1,
                            track_cursor,
                            hover_x_frac,
                            smith_mode,
                            smith_zoom,
                            smith_pan,
                        ) = {
                            let mut st = ui_paint.borrow_mut();
                            st.plot_x_range = Some((bx + pad_l, pw));
                            st.plot_y_range = Some((by + pad_t, ph));
                            (
                                st.cursors_enabled,
                                st.c1_frac,
                                st.c2_frac,
                                st.show_phase,
                                st.dotted_secondary,
                                st.dark_mode_plots,
                                st.view_x0,
                                st.view_x1,
                                st.view_y0,
                                st.view_y1,
                                st.track_cursor,
                                st.hover_x_frac,
                                st.smith_mode,
                                st.smith_zoom,
                                st.smith_pan,
                            )
                        };
                        let (bg, grid) = if dark_mode_plots {
                            (theme_bg, theme_grid)
                        } else {
                            (rgb(0xFFFFFF), rgb(0xD0D4DC))
                        };
                        w.paint_quad(gpui::fill(bounds, bg));

                        if smith_mode && is_sparam_waveforms(&waveforms) {
                            let plot_bounds = Bounds::new(
                                point(px((bx + pad_l) as f32), px((by + pad_t) as f32)),
                                gpui::size(px(pw as f32), px(ph as f32)),
                            );
                            let view = SmithView::fit(
                                bx + pad_l,
                                by + pad_t,
                                pw,
                                ph,
                                smith_zoom,
                                smith_pan.0,
                                smith_pan.1,
                            );
                            w.with_content_mask(Some(ContentMask { bounds: plot_bounds }), |w| {
                                let mut gpath = PathBuilder::stroke(px(1.0));
                                for &r in &[0.0, 0.2, 0.5, 1.0, 2.0, 5.0] {
                                    let pts = smith_resistance_circle_points(r, 72);
                                    for (i, &(re, im)) in pts.iter().enumerate() {
                                        let (sx, sy) = view.to_screen(re, im);
                                        let p = point(px(sx as f32), px(sy as f32));
                                        if i == 0 {
                                            gpath.move_to(p);
                                        } else {
                                            gpath.line_to(p);
                                        }
                                    }
                                }
                                for &x in &[-5.0, -2.0, -1.0, -0.5, -0.2, 0.2, 0.5, 1.0, 2.0, 5.0] {
                                    let pts = smith_reactance_arc_points(x, 48);
                                    for (i, &(re, im)) in pts.iter().enumerate() {
                                        let (sx, sy) = view.to_screen(re, im);
                                        let p = point(px(sx as f32), px(sy as f32));
                                        if i == 0 {
                                            gpath.move_to(p);
                                        } else {
                                            gpath.line_to(p);
                                        }
                                    }
                                }
                                let (ax0, ay0) = view.to_screen(-1.0, 0.0);
                                let (ax1, ay1) = view.to_screen(1.0, 0.0);
                                gpath.move_to(point(px(ax0 as f32), px(ay0 as f32)));
                                gpath.line_to(point(px(ax1 as f32), px(ay1 as f32)));
                                if let Ok(path) = gpath.build() {
                                    w.paint_path(path, grid);
                                }

                                for wf in waveforms.iter().filter(|w| {
                                    w.visible
                                        && w.is_complex()
                                        && !w.x.is_empty()
                                        && is_smith_reflection_trace(&w.name)
                                }) {
                                    if wf.x.len() == 1 {
                                        let (re, im) = polar_to_gamma(wf.y[0], wf.phase_deg[0]);
                                        let (sx, sy) = view.to_screen(re, im);
                                        let dot = Bounds {
                                            origin: point(px((sx - 3.0) as f32), px((sy - 3.0) as f32)),
                                            size: gpui::size(px(6.0), px(6.0)),
                                        };
                                        w.paint_quad(gpui::fill(dot, rgb(wf.color)));
                                        continue;
                                    }
                                    let mut trace = PathBuilder::stroke(px(1.8));
                                    for idx in 0..wf.x.len() {
                                        let (re, im) = polar_to_gamma(wf.y[idx], wf.phase_deg[idx]);
                                        let (sx, sy) = view.to_screen(re, im);
                                        let pt = point(px(sx as f32), px(sy as f32));
                                        if idx == 0 {
                                            trace.move_to(pt);
                                        } else {
                                            trace.line_to(pt);
                                        }
                                    }
                                    if let Ok(path) = trace.build() {
                                        w.paint_path(path, rgb(wf.color));
                                    }
                                }

                                if cursors_enabled {
                                    let empty_ports = std::collections::HashMap::new();
                                    for (frac, col) in [(c1_frac, c1_color), (c2_frac, c2_color)] {
                                        if let Some(ro) = compute_smith_cursor_readout(&waveforms, frac, &empty_ports, 50.0) {
                                            for sig in &ro.signals {
                                                let (sx, sy) = view.to_screen(sig.re, sig.im);
                                                let dot = Bounds {
                                                    origin: point(px((sx - 3.5) as f32), px((sy - 3.5) as f32)),
                                                    size: gpui::size(px(7.0), px(7.0)),
                                                };
                                                w.paint_quad(gpui::fill(dot, col));
                                            }
                                        }
                                    }
                                }
                            });
                            return;
                        }

                        let frame = PlotFrame::compute_xy(
                            &waveforms,
                            view_x0,
                            view_x1,
                            view_y0,
                            view_y1,
                            bx + pad_l,
                            by + pad_t,
                            pw,
                            ph,
                        );

                        // Gridlines (logarithmic decades for Bode X-axis, 4x4 linear otherwise)
                        let mut gpath = PathBuilder::stroke(px(1.0));
                        for step in 0..=4 {
                            let frac = step as f64 / 4.0;
                            let gy = by + pad_t + frac * ph;
                            gpath.move_to(point(px((bx + pad_l) as f32), px(gy as f32)));
                            gpath.line_to(point(px((bx + pad_l + pw) as f32), px(gy as f32)));
                        }
                        if let Some(f) = frame.filter(|f| f.bode && f.log_span > 0.0) {
                            let d_start = f.log_min.floor() as i32;
                            let d_end = (f.log_min + f.log_span).ceil() as i32;
                            for dec in d_start..=d_end {
                                let frac = (dec as f64 - f.log_min) / f.log_span;
                                if (-0.001..=1.001).contains(&frac) {
                                    let gx = bx + pad_l + frac.clamp(0.0, 1.0) * pw;
                                    gpath.move_to(point(px(gx as f32), px((by + pad_t) as f32)));
                                    gpath.line_to(point(px(gx as f32), px((by + pad_t + ph) as f32)));
                                }
                            }
                        } else {
                            for step in 0..=4 {
                                let frac = step as f64 / 4.0;
                                let gx = bx + pad_l + frac * pw;
                                gpath.move_to(point(px(gx as f32), px((by + pad_t) as f32)));
                                gpath.line_to(point(px(gx as f32), px((by + pad_t + ph) as f32)));
                            }
                        }
                        if let Ok(path) = gpath.build() {
                            w.paint_path(path, grid);
                        }

                        let Some(frame) = frame else {
                            return;
                        };
                        let bode = frame.bode;

                        let plot_bounds = Bounds::new(
                            point(px((bx + pad_l) as f32), px((by + pad_t) as f32)),
                            gpui::size(px(pw as f32), px(ph as f32)),
                        );
                        let clip_f = (bx + pad_l, by + pad_t, bx + pad_l + pw, by + pad_t + ph);
                        w.with_content_mask(Some(ContentMask { bounds: plot_bounds }), |w| {
                            for wf in waveforms.iter().filter(|w| w.visible && !w.x.is_empty()) {
                                let is_cur = is_current_trace(&wf.name);
                                if wf.x.len() == 1 {
                                    let val = if bode && wf.is_complex() {
                                        SpiceWaveform::mag_db(wf.y[0])
                                    } else {
                                        wf.y[0]
                                    };
                                    let sx = frame.x_to_px(wf.x[0]);
                                    let sy = frame.y_to_px_for(val, is_cur);
                                    let dot = Bounds {
                                        origin: point(px((sx - 3.0) as f32), px((sy - 3.0) as f32)),
                                        size: gpui::size(px(6.0), px(6.0)),
                                    };
                                    w.paint_quad(gpui::fill(dot, rgb(wf.color)));
                                    if bode
                                        && show_phase
                                        && wf.is_complex()
                                        && let Some(&deg) = wf.phase_deg.first()
                                    {
                                        let py = frame.phase_to_px(deg);
                                        let phase_rgba = (wf.color << 8) | 0xA8;
                                        let pdot = Bounds {
                                            origin: point(px((sx - 2.5) as f32), px((py - 2.5) as f32)),
                                            size: gpui::size(px(5.0), px(5.0)),
                                        };
                                        w.paint_quad(gpui::fill(pdot, rgba(phase_rgba)));
                                    }
                                    continue;
                                }
                                // Primary trace: linear Y (TRAN/DC) or Magnitude dB (AC Bode, left axis).
                                // Current traces (`i(...)` / `#branch`) clip first and dash in
                                // pixel lengths when `dotted_secondary` is enabled.
                                let dot_primary = dotted_secondary && is_cur;
                                let mut trace = PathBuilder::stroke(px(1.8));
                                let mut prev_pt: Option<(f64, f64)> = None;
                                let mut dash_phase = 0.0;
                                let mut last_dash_end: Option<(f32, f32)> = None;
                                for (idx, (&xv, &yv)) in wf.x.iter().zip(wf.y.iter()).enumerate() {
                                    let val = if bode && wf.is_complex() { SpiceWaveform::mag_db(yv) } else { yv };
                                    let sx = frame.x_to_px(xv);
                                    let sy = frame.y_to_px_for(val, is_cur);
                                    if dot_primary {
                                        if let Some((px0, py0)) = prev_pt {
                                            if let Some((cx0, cy0, cx1, cy1)) = clip_segment(
                                                px0, py0, sx, sy, clip_f.0, clip_f.1, clip_f.2, clip_f.3,
                                            ) {
                                                dash_segment_pixels(
                                                    cx0,
                                                    cy0,
                                                    cx1,
                                                    cy1,
                                                    6.0,
                                                    4.0,
                                                    &mut dash_phase,
                                                    |ax, ay, bx, by| {
                                                        emit_continuous_dash_segment(
                                                            ax,
                                                            ay,
                                                            bx,
                                                            by,
                                                            &mut last_dash_end,
                                                            |is_move, x, y| {
                                                                let p = point(px(x), px(y));
                                                                if is_move {
                                                                    trace.move_to(p);
                                                                } else {
                                                                    trace.line_to(p);
                                                                }
                                                            },
                                                        );
                                                    },
                                                );
                                            } else {
                                                last_dash_end = None;
                                            }
                                        }
                                        prev_pt = Some((sx, sy));
                                    } else {
                                        let pt = point(px(sx as f32), px(sy as f32));
                                        if idx == 0 {
                                            trace.move_to(pt);
                                        } else {
                                            trace.line_to(pt);
                                        }
                                    }
                                }
                                if let Ok(path) = trace.build() {
                                    w.paint_path(path, rgb(wf.color));
                                }

                                // Secondary Bode trace: Phase degrees (right axis, -180°..+180°, dotted or solid)
                                if bode && show_phase && wf.is_complex() {
                                    let mut ptrace = PathBuilder::stroke(px(1.2));
                                    let mut prev: Option<(f64, f64, f64)> = None;
                                    let mut phase_dash = 0.0;
                                    let mut last_phase_end: Option<(f32, f32)> = None;
                                    for (&xv, &deg) in wf.x.iter().zip(wf.phase_deg.iter()) {
                                        let sx = frame.x_to_px(xv);
                                        let sy = frame.phase_to_px(deg);
                                        if let Some((px0, py0, prev_deg)) = prev {
                                            // Skip drawing across ±180° phase wrap discontinuities
                                            if (deg - prev_deg).abs() <= 180.0 {
                                                if dotted_secondary {
                                                    if let Some((cx0, cy0, cx1, cy1)) = clip_segment(
                                                        px0, py0, sx, sy, clip_f.0, clip_f.1, clip_f.2, clip_f.3,
                                                    ) {
                                                        dash_segment_pixels(
                                                            cx0,
                                                            cy0,
                                                            cx1,
                                                            cy1,
                                                            6.0,
                                                            4.0,
                                                            &mut phase_dash,
                                                            |ax, ay, bx, by| {
                                                                emit_continuous_dash_segment(
                                                                    ax,
                                                                    ay,
                                                                    bx,
                                                                    by,
                                                                    &mut last_phase_end,
                                                                    |is_move, x, y| {
                                                                        let p = point(px(x), px(y));
                                                                        if is_move {
                                                                            ptrace.move_to(p);
                                                                        } else {
                                                                            ptrace.line_to(p);
                                                                        }
                                                                    },
                                                                );
                                                            },
                                                        );
                                                    } else {
                                                        last_phase_end = None;
                                                    }
                                                } else {
                                                    emit_continuous_dash_segment(
                                                        px0,
                                                        py0,
                                                        sx,
                                                        sy,
                                                        &mut last_phase_end,
                                                        |is_move, x, y| {
                                                            let p = point(px(x), px(y));
                                                            if is_move {
                                                                ptrace.move_to(p);
                                                            } else {
                                                                ptrace.line_to(p);
                                                            }
                                                        },
                                                    );
                                                }
                                            } else {
                                                last_phase_end = None;
                                            }
                                        }
                                        prev = Some((sx, sy, deg));
                                    }
                                    if let Ok(path) = ptrace.build() {
                                        let phase_rgba = (wf.color << 8) | 0xA8;
                                        w.paint_path(path, rgba(phase_rgba));
                                    }
                                }
                            }
                        });

                        // Live hover tracking crosshair (`eeschema.Simulator.toggleTrackCursor`,
                        // `sim_plot_tab.cpp:1406-1500`): dotted vertical line + trace-colored
                        // intersection dots at hovered X.
                        if track_cursor
                            && let Some(hf) = hover_x_frac
                            && let Some(at) = to_view(hf, view_x0, view_x1)
                        {
                            let hx_px = bx + pad_l + at * pw;
                            let mut hpath = PathBuilder::stroke(px(1.0));
                            let mut hdash = 0.0_f64;
                            dash_segment_pixels(
                                hx_px,
                                by + pad_t,
                                hx_px,
                                by + pad_t + ph,
                                4.0,
                                4.0,
                                &mut hdash,
                                |ax, ay, bx2, by2| {
                                    hpath.move_to(point(px(ax as f32), px(ay as f32)));
                                    hpath.line_to(point(px(bx2 as f32), px(by2 as f32)));
                                },
                            );
                            if let Ok(path) = hpath.build() {
                                let col = if dark_mode_plots { rgba(0xFFFFFF99) } else { rgba(0x24292F99) };
                                w.paint_path(path, col);
                            }
                            if let Some(ro) = compute_cursor_readout(&waveforms, hf, hf) {
                                for sig in &ro.signals {
                                    let sy = frame.y_to_px_for(sig.y1, is_current_trace(&sig.name));
                                    if sy >= by + pad_t && sy <= by + pad_t + ph {
                                        let dot = Bounds {
                                            origin: point(px((hx_px - 3.0) as f32), px((sy - 3.0) as f32)),
                                            size: gpui::size(px(6.0), px(6.0)),
                                        };
                                        w.paint_quad(gpui::fill(dot, rgb(sig.color)));
                                    }
                                    if bode
                                        && show_phase
                                        && let Some(deg) = sig.phase1_deg
                                    {
                                        let py = frame.phase_to_px(deg);
                                        if py >= by + pad_t && py <= by + pad_t + ph {
                                            let phase_rgba = (sig.color << 8) | 0xA8;
                                            let pdot = Bounds {
                                                origin: point(px((hx_px - 2.5) as f32), px((py - 2.5) as f32)),
                                                size: gpui::size(px(5.0), px(5.0)),
                                            };
                                            w.paint_quad(gpui::fill(pdot, rgba(phase_rgba)));
                                        }
                                    }
                                }
                            }
                        }

                        // Interactive C1 / C2 measurement cursors
                        if cursors_enabled {
                            for (frac, col) in [(c1_frac, c1_color), (c2_frac, c2_color)] {
                                let Some(at) = to_view(frac, view_x0, view_x1) else { continue };
                                let cx_px = bx + pad_l + at * pw;
                                let mut cpath = PathBuilder::stroke(px(1.3));
                                cpath.move_to(point(px(cx_px as f32), px((by + pad_t) as f32)));
                                cpath.line_to(point(px(cx_px as f32), px((by + pad_t + ph) as f32)));
                                if let Ok(path) = cpath.build() {
                                    w.paint_path(path, col);
                                }
                            }
                        }
                    });
                },
            )
            .size_full(),
        )
}

pub fn render_spice_sim_dialog(
    state: &SpiceSimState,
    theme: &Theme,
    on_action: &SpiceSimCallback,
) -> impl IntoElement {
    let cb_close = on_action.clone();
    let cb_run = on_action.clone();

    let mut analysis_bar = div().flex().flex_row().gap_1();
    let plot_mode = native_plot_analysis(&state.deck);
    if let Some(label) = plot_mode {
        analysis_bar = analysis_bar.child(
            div().px_2().py(px(2.0)).bg(theme.active()).text_size(px(10.0)).child(label),
        );
    }
    for mode in [
        SpiceAnalysis::OperatingPoint,
        SpiceAnalysis::Transient,
        SpiceAnalysis::AcSweep,
        SpiceAnalysis::DcSweep,
    ] {
        let active = plot_mode.is_none() && state.analysis == mode;
        let cb = on_action.clone();
        analysis_bar = analysis_bar.child(
            div()
                .px_2()
                .py(px(2.0))
                .cursor_pointer()
                .bg(if active { theme.active() } else { theme.panel() })
                .border_1()
                .border_color(if active { theme.accent() } else { theme.line() })
                .text_size(px(10.0))
                .text_color(if active { theme.text() } else { theme.dim() })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cb(SpiceSimAction::SetAnalysis(mode), window, cx);
                })
                .child(mode.label()),
        );
    }
    let cb_edit_analysis = on_action.clone();
    let cb_user_signals = on_action.clone();
    let user_sig_count = state.user_defined_signals.len();
    analysis_bar = analysis_bar
        .child(
            div()
                .px_2()
                .py(px(2.0))
                .cursor_pointer()
                .bg(theme.panel())
                .border_1()
                .border_color(theme.line())
                .text_size(px(10.0))
                .text_color(theme.dim())
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cb_edit_analysis(SpiceSimAction::EditAnalysis, window, cx);
                })
                .child("Edit…"),
        )
        .child(
            div()
                .px_2()
                .py(px(2.0))
                .cursor_pointer()
                .bg(theme.panel())
                .border_1()
                .border_color(if user_sig_count > 0 { theme.accent() } else { theme.line() })
                .text_size(px(10.0))
                .text_color(if user_sig_count > 0 { theme.text() } else { theme.dim() })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cb_user_signals(SpiceSimAction::EditUserSignals, window, cx);
                })
                .child(SharedString::from(if user_sig_count > 0 {
                    format!("Signals ({user_sig_count})")
                } else {
                    "Signals…".to_string()
                })),
        );

    let waveforms = state
        .result
        .as_ref()
        .map(|r| r.waveforms.clone())
        .unwrap_or_default();

    let (
        cursors_enabled,
        c1_frac,
        c2_frac,
        active_cursor,
        show_phase,
        show_legend,
        dotted_secondary,
        dark_mode_plots,
        show_tuner,
        show_probes,
        show_netlist,
        show_console,
        show_side_panel,
        tuner_overrides,
        selected_tuners,
        custom_probes,
        view_x0,
        view_x1,
        view_y0,
        view_y1,
        track_cursor,
        hover_x_frac,
        can_undo_zoom,
        can_redo_zoom,
        export_notice,
        smith_mode,
    ) = {
        let st = state.ui.borrow();
        (
            st.cursors_enabled,
            st.c1_frac,
            st.c2_frac,
            st.active_cursor,
            st.show_phase,
            st.show_legend,
            st.dotted_secondary,
            st.dark_mode_plots,
            st.show_tuner,
            st.show_probes,
            st.show_netlist,
            st.show_console,
            st.show_side_panel,
            st.tuner_overrides.clone(),
            st.selected_tuners.clone(),
            st.custom_probes.clone(),
            st.view_x0,
            st.view_x1,
            st.view_y0,
            st.view_y1,
            st.track_cursor,
            st.hover_x_frac,
            !st.zoom_undo_stack.is_empty(),
            !st.zoom_redo_stack.is_empty(),
            st.export_notice.clone(),
            st.smith_mode,
        )
    };
    let is_zoomed = view_x0 > 1e-6 || view_x1 < 1.0 - 1e-6 || view_y0 > 1e-6 || view_y1 < 1.0 - 1e-6;
    let mut tunables = extract_tunable_components(&state.deck);
    if !selected_tuners.is_empty() {
        // Show components explicitly picked via `eeschema.Simulation.tune` at the top
        // (most recently picked first) so they are immediately visible without scrolling.
        tunables.sort_by_key(|c| {
            selected_tuners
                .iter()
                .rposition(|r| r.eq_ignore_ascii_case(&c.refdes))
                .map(|rev_idx| (0usize, selected_tuners.len() - 1 - rev_idx))
                .unwrap_or((1usize, 0))
        });
    }
    let (all_nodes, _) = extract_spice_signals_and_sources(&state.deck);
    let bode = is_bode_plot(&waveforms);
    let is_sparam = is_sparam_waveforms(&waveforms) || state.is_sparam_run();
    let smith_active = smith_mode && is_sparam_waveforms(&waveforms);
    let deck_for_smith = state.result_deck.as_deref().unwrap_or(&state.deck);
    let smith_port_z0s = parse_smith_port_impedances_opt(deck_for_smith);
    let smith_z0 = parse_smith_reference_impedance(deck_for_smith);
    let smith_cursor_readout = if smith_active && cursors_enabled {
        compute_smith_cursor_readout_opt(&waveforms, c1_frac, &smith_port_z0s, smith_z0)
    } else {
        None
    };
    let has_secondary_traces =
        (!smith_active && bode && show_phase)
            || waveforms.iter().any(|w| w.visible && is_current_trace(&w.name));
    let cursor_readout = if cursors_enabled && !smith_active {
        compute_cursor_readout(&waveforms, c1_frac, c2_frac)
    } else {
        None
    };
    let track_readout = if track_cursor && let Some(hf) = hover_x_frac {
        compute_cursor_readout(&waveforms, hf, hf)
    } else {
        None
    };

    // Interactive cursor, Bode phase, Zoom, Tuner, Probes & Export CSV controls bar
    let ui_cur_toggle = state.ui.clone();
    let ui_c1 = state.ui.clone();
    let ui_c2 = state.ui.clone();
    let ui_step_l = state.ui.clone();
    let ui_step_r = state.ui.clone();
    let ui_phase = state.ui.clone();
    let ui_legend = state.ui.clone();
    let ui_dotted = state.ui.clone();
    let ui_dark = state.ui.clone();
    let ui_zoom_in = state.ui.clone();
    let ui_zoom_out = state.ui.clone();
    let ui_zoom_y_in = state.ui.clone();
    let ui_zoom_y_out = state.ui.clone();
    let ui_track = state.ui.clone();
    let ui_zoom_fit = state.ui.clone();
    let ui_zoom_undo = state.ui.clone();
    let ui_zoom_redo = state.ui.clone();
    let ui_tuner = state.ui.clone();
    let ui_probes = state.ui.clone();
    let ui_netlist = state.ui.clone();
    let ui_console = state.ui.clone();
    let ui_side = state.ui.clone();
    let ui_csv = state.ui.clone();
    let ui_png = state.ui.clone();
    let export_result_png = state.result.clone();
    let export_source_png = state.source_schematic.clone();
    let can_export_csv = state.result.as_ref().is_some_and(|r| {
        r.waveforms.iter().any(|w| w.visible && !w.x.is_empty()) || !r.op_values.is_empty()
    });
    let export_result = state.result.clone();
    let export_source = state.source_schematic.clone();
    let export_analysis = state.result_analysis.unwrap_or(state.analysis);
    let has_waveforms = waveforms.iter().any(|w| w.visible && !w.x.is_empty());
    let tuned_count = tuner_overrides.len();
    let tools_bar = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap_2()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .cursor_pointer()
                        .bg(if cursors_enabled { theme.active() } else { theme.raise() })
                        .border_1()
                        .border_color(if cursors_enabled { theme.accent() } else { theme.line() })
                        .text_size(px(10.0))
                        .text_color(if cursors_enabled { theme.text() } else { theme.dim() })
                        .on_mouse_down(MouseButton::Left, move |_, window, _| {
                            let mut st = ui_cur_toggle.borrow_mut();
                            st.cursors_enabled = !st.cursors_enabled;
                            window.refresh();
                        })
                        .child("Cursors"),
                )
                .when(cursors_enabled, |d| {
                    d.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(if active_cursor == 0 { theme.active() } else { theme.raise() })
                            .border_1()
                            .border_color(theme.accent())
                            .text_size(px(10.0))
                            .text_color(theme.accent())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                ui_c1.borrow_mut().active_cursor = 0;
                                window.refresh();
                            })
                            .child("C1"),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(if active_cursor == 1 { theme.active() } else { theme.raise() })
                            .border_1()
                            .border_color(theme.warn())
                            .text_size(px(10.0))
                            .text_color(theme.warn())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                ui_c2.borrow_mut().active_cursor = 1;
                                window.refresh();
                            })
                            .child("C2"),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(theme.line())
                            .text_size(px(10.0))
                            .text_color(theme.dim())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_step_l.borrow_mut();
                                if st.active_cursor == 1 {
                                    st.c2_frac = (st.c2_frac - 0.02 * (st.view_x1 - st.view_x0)).clamp(0.0, 1.0);
                                } else {
                                    st.c1_frac = (st.c1_frac - 0.02 * (st.view_x1 - st.view_x0)).clamp(0.0, 1.0);
                                }
                                window.refresh();
                            })
                            .child("<"),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(theme.line())
                            .text_size(px(10.0))
                            .text_color(theme.dim())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_step_r.borrow_mut();
                                if st.active_cursor == 1 {
                                    st.c2_frac = (st.c2_frac + 0.02 * (st.view_x1 - st.view_x0)).clamp(0.0, 1.0);
                                } else {
                                    st.c1_frac = (st.c1_frac + 0.02 * (st.view_x1 - st.view_x0)).clamp(0.0, 1.0);
                                }
                                window.refresh();
                            })
                            .child(">"),
                    )
                })
                .when(is_sparam || smith_mode, |d| {
                    let cb_smith = on_action.clone();
                    d.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(if smith_mode { theme.active() } else { theme.raise() })
                            .border_1()
                            .border_color(if smith_mode { theme.accent() } else { theme.line() })
                            .text_size(px(10.0))
                            .text_color(if smith_mode { theme.text() } else { theme.dim() })
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                cb_smith(SpiceSimAction::ToggleSmithChart, window, cx);
                            })
                            .child(if smith_mode { "Smith: On" } else { "Smith" }),
                    )
                })
                .when(bode && !smith_active, |d| {
                    d.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(if show_phase { theme.active() } else { theme.raise() })
                            .border_1()
                            .border_color(if show_phase { theme.accent() } else { theme.line() })
                            .text_size(px(10.0))
                            .text_color(if show_phase { theme.text() } else { theme.dim() })
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_phase.borrow_mut();
                                st.show_phase = !st.show_phase;
                                window.refresh();
                            })
                            .child(if show_phase { "Phase: On" } else { "Phase: Off" }),
                    )
                })
                .when(has_secondary_traces, |d| {
                    d.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(if dotted_secondary { theme.active() } else { theme.raise() })
                            .border_1()
                            .border_color(if dotted_secondary { theme.accent() } else { theme.line() })
                            .text_size(px(10.0))
                            .text_color(if dotted_secondary { theme.text() } else { theme.dim() })
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_dotted.borrow_mut();
                                st.dotted_secondary = !st.dotted_secondary;
                                window.refresh();
                            })
                            .child(if dotted_secondary { "Dotted" } else { "Solid" }),
                    )
                })
                .child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .cursor_pointer()
                        .bg(if show_legend { theme.active() } else { theme.raise() })
                        .border_1()
                        .border_color(if show_legend { theme.accent() } else { theme.line() })
                        .text_size(px(10.0))
                        .text_color(if show_legend { theme.text() } else { theme.dim() })
                        .on_mouse_down(MouseButton::Left, move |_, window, _| {
                            let mut st = ui_legend.borrow_mut();
                            st.show_legend = !st.show_legend;
                            window.refresh();
                        })
                        .child("Legend"),
                )
                .child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .cursor_pointer()
                        .bg(if dark_mode_plots { theme.active() } else { theme.raise() })
                        .border_1()
                        .border_color(if dark_mode_plots { theme.accent() } else { theme.line() })
                        .text_size(px(10.0))
                        .text_color(if dark_mode_plots { theme.text() } else { theme.dim() })
                        .on_mouse_down(MouseButton::Left, move |_, window, _| {
                            let mut st = ui_dark.borrow_mut();
                            st.dark_mode_plots = !st.dark_mode_plots;
                            window.refresh();
                        })
                        .child(if dark_mode_plots { "Dark" } else { "Light" }),
                )
                .child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .cursor_pointer()
                        .bg(if show_netlist { theme.active() } else { theme.raise() })
                        .border_1()
                        .border_color(if show_netlist { theme.accent() } else { theme.line() })
                        .text_size(px(10.0))
                        .text_color(if show_netlist { theme.text() } else { theme.dim() })
                        .on_mouse_down(MouseButton::Left, move |_, window, _| {
                            let mut st = ui_netlist.borrow_mut();
                            st.show_netlist = !st.show_netlist;
                            window.refresh();
                        })
                        .child("Netlist"),
                )
                .child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .cursor_pointer()
                        .bg(if show_console { theme.active() } else { theme.raise() })
                        .border_1()
                        .border_color(if show_console { theme.accent() } else { theme.line() })
                        .text_size(px(10.0))
                        .text_color(if show_console { theme.text() } else { theme.dim() })
                        .on_mouse_down(MouseButton::Left, move |_, window, _| {
                            let mut st = ui_console.borrow_mut();
                            st.show_console = !st.show_console;
                            window.refresh();
                        })
                        .child("Console"),
                )
                .child(
                    div()
                        .px_2()
                        .py(px(2.0))
                        .cursor_pointer()
                        .bg(if show_side_panel { theme.active() } else { theme.raise() })
                        .border_1()
                        .border_color(if show_side_panel { theme.accent() } else { theme.line() })
                        .text_size(px(10.0))
                        .text_color(if show_side_panel { theme.text() } else { theme.dim() })
                        .on_mouse_down(MouseButton::Left, move |_, window, _| {
                            let mut st = ui_side.borrow_mut();
                            st.show_side_panel = !st.show_side_panel;
                            window.refresh();
                        })
                        .child("Side Panel"),
                )
                .child({
                    let cb = on_action.clone();
                    div()
                        .px_2()
                        .py(px(2.0))
                        .cursor_pointer()
                        .bg(theme.raise())
                        .border_1()
                        .border_color(theme.line())
                        .text_size(px(10.0))
                        .text_color(theme.dim())
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cb(SpiceSimAction::StartProbe, window, cx);
                        })
                        .child("Probe...")
                })
                .child({
                    let cb = on_action.clone();
                    div()
                        .px_2()
                        .py(px(2.0))
                        .cursor_pointer()
                        .bg(theme.raise())
                        .border_1()
                        .border_color(theme.line())
                        .text_size(px(10.0))
                        .text_color(theme.dim())
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            cb(SpiceSimAction::StartTune, window, cx);
                        })
                        .child("Tune...")
                })
                .when(!tunables.is_empty(), |d| {
                    let lbl = if tuned_count > 0 {
                        format!("Tuner ({tuned_count})")
                    } else {
                        "Tuner".to_string()
                    };
                    d.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(if show_tuner { theme.active() } else { theme.raise() })
                            .border_1()
                            .border_color(if show_tuner || tuned_count > 0 { theme.accent() } else { theme.line() })
                            .text_size(px(10.0))
                            .text_color(if show_tuner { theme.text() } else { theme.dim() })
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_tuner.borrow_mut();
                                let next = !(st.show_side_panel && st.show_tuner);
                                st.show_tuner = next;
                                if next {
                                    st.show_side_panel = true;
                                }
                                window.refresh();
                            })
                            .child(SharedString::from(lbl)),
                    )
                })
                .when(!all_nodes.is_empty(), |d| {
                    let lbl = if !custom_probes.is_empty() {
                        format!("Probes ({})", custom_probes.len())
                    } else {
                        "Probes".to_string()
                    };
                    d.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(if show_probes { theme.active() } else { theme.raise() })
                            .border_1()
                            .border_color(if show_probes || !custom_probes.is_empty() { theme.accent() } else { theme.line() })
                            .text_size(px(10.0))
                            .text_color(if show_probes { theme.text() } else { theme.dim() })
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_probes.borrow_mut();
                                let next = !(st.show_side_panel && st.show_probes);
                                st.show_probes = next;
                                if next {
                                    st.show_side_panel = true;
                                }
                                window.refresh();
                            })
                            .child(SharedString::from(lbl)),
                    )
                })
                .when(has_waveforms, |d| {
                    d.child(
                        div()
                            .px(px(5.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(theme.line())
                            .text_size(px(10.0))
                            .text_color(theme.dim())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_zoom_in.borrow_mut();
                                let (nx0, nx1) = zoom_x_window(st.view_x0, st.view_x1, 0.5, 0.5);
                                if st.apply_zoom_x(nx0, nx1) {
                                    window.refresh();
                                }
                            })
                            .child("+"),
                    )
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(theme.line())
                            .text_size(px(10.0))
                            .text_color(theme.dim())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_zoom_out.borrow_mut();
                                let (nx0, nx1) = zoom_x_window(st.view_x0, st.view_x1, 0.5, 2.0);
                                if st.apply_zoom_x(nx0, nx1) {
                                    window.refresh();
                                }
                            })
                            .child("−"),
                    )
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(theme.line())
                            .text_size(px(10.0))
                            .text_color(theme.dim())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_zoom_y_in.borrow_mut();
                                let (ny0, ny1) = zoom_x_window(st.view_y0, st.view_y1, 0.5, 0.75);
                                if st.apply_zoom_y(ny0, ny1) {
                                    window.refresh();
                                }
                            })
                            .child("Y+"),
                    )
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(theme.line())
                            .text_size(px(10.0))
                            .text_color(theme.dim())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_zoom_y_out.borrow_mut();
                                let (ny0, ny1) = zoom_x_window(st.view_y0, st.view_y1, 0.5, 1.0 / 0.75);
                                if st.apply_zoom_y(ny0, ny1) {
                                    window.refresh();
                                }
                            })
                            .child("Y−"),
                    )
                    .child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(if track_cursor { theme.active() } else { theme.raise() })
                            .border_1()
                            .border_color(if track_cursor { theme.accent() } else { theme.line() })
                            .text_size(px(10.0))
                            .text_color(if track_cursor { theme.text() } else { theme.dim() })
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                let mut st = ui_track.borrow_mut();
                                st.track_cursor = !st.track_cursor;
                                if !st.track_cursor {
                                    st.hover_x_frac = None;
                                }
                                window.refresh();
                            })
                            .child("Track"),
                    )
                    .when(is_zoomed, |d| {
                        d.child(
                            div()
                                .px_2()
                                .py(px(2.0))
                                .cursor_pointer()
                                .bg(theme.active())
                                .border_1()
                                .border_color(theme.accent())
                                .text_size(px(10.0))
                                .text_color(theme.text())
                                .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                    let mut st = ui_zoom_fit.borrow_mut();
                                    if st.apply_fit() {
                                        window.refresh();
                                    }
                                })
                                .child("Fit"),
                        )
                    })
                    .when(can_undo_zoom, |d| {
                        d.child(
                            div()
                                .px_2()
                                .py(px(2.0))
                                .cursor_pointer()
                                .bg(theme.raise())
                                .border_1()
                                .border_color(theme.line())
                                .text_size(px(10.0))
                                .text_color(theme.dim())
                                .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                    if ui_zoom_undo.borrow_mut().undo_zoom() {
                                        window.refresh();
                                    }
                                })
                                .child("Undo"),
                        )
                    })
                    .when(can_redo_zoom, |d| {
                        d.child(
                            div()
                                .px_2()
                                .py(px(2.0))
                                .cursor_pointer()
                                .bg(theme.raise())
                                .border_1()
                                .border_color(theme.line())
                                .text_size(px(10.0))
                                .text_color(theme.dim())
                                .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                    if ui_zoom_redo.borrow_mut().redo_zoom() {
                                        window.refresh();
                                    }
                                })
                                .child("Redo"),
                        )
                    })
                })
                .when(can_export_csv, |d| {
                    d.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(theme.line())
                            .text_size(px(10.0))
                            .text_color(theme.text())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                if let Some(res) = export_result.as_ref() {
                                    let dir = export_source
                                        .as_deref()
                                        .and_then(|p| p.parent())
                                        .filter(|d| d.is_dir())
                                        .map(PathBuf::from)
                                        .unwrap_or_else(spice_temp_base);
                                    let stem = export_source
                                        .as_deref()
                                        .and_then(|p| p.file_stem())
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("spice");
                                    let smith_on = ui_csv.borrow().smith_mode;
                                    let filtered = smith_filtered_result(res, smith_on);
                                    let notice = match write_spice_csv(&dir, stem, export_analysis, &filtered) {
                                        Ok(path) => (true, format!("Exported {}", path.display())),
                                        Err(e) => (false, e),
                                    };
                                    ui_csv.borrow_mut().export_notice = Some(notice);
                                    window.refresh();
                                }
                            })
                            .child("Export CSV"),
                    )
                })
                .when(has_waveforms, |d| {
                    d.child(
                        div()
                            .px_2()
                            .py(px(2.0))
                            .cursor_pointer()
                            .bg(theme.raise())
                            .border_1()
                            .border_color(theme.line())
                            .text_size(px(10.0))
                            .text_color(theme.text())
                            .on_mouse_down(MouseButton::Left, move |_, window, _| {
                                if let Some(res) = export_result_png.as_ref() {
                                    let (sp, sl, ds, dm, vx0, vx1, vy0, vy1, cur) = {
                                        let st = ui_png.borrow();
                                        (
                                            st.show_phase,
                                            st.show_legend,
                                            st.dotted_secondary,
                                            st.dark_mode_plots,
                                            st.view_x0,
                                            st.view_x1,
                                            st.view_y0,
                                            st.view_y1,
                                            st.cursors_enabled.then_some((st.c1_frac, st.c2_frac)),
                                        )
                                    };
                                    let notice = match render_spice_plot_png_xy(
                                        &res.waveforms,
                                        sp,
                                        sl,
                                        ds,
                                        dm,
                                        vx0,
                                        vx1,
                                        vy0,
                                        vy1,
                                        cur,
                                        1200,
                                        600,
                                    ) {
                                        Ok(png) => {
                                            let dir = export_source_png
                                                .as_deref()
                                                .and_then(|p| p.parent())
                                                .filter(|d| d.is_dir())
                                                .map(PathBuf::from)
                                                .unwrap_or_else(spice_temp_base);
                                            let stem = export_source_png
                                                .as_deref()
                                                .and_then(|p| p.file_stem())
                                                .and_then(|s| s.to_str())
                                                .unwrap_or("spice");
                                            match write_spice_png(&dir, stem, export_analysis, &png) {
                                                Ok(path) => (true, format!("Exported {}", path.display())),
                                                Err(e) => (false, e),
                                            }
                                        }
                                        Err(e) => (false, e),
                                    };
                                    ui_png.borrow_mut().export_notice = Some(notice);
                                    window.refresh();
                                }
                            })
                            .child("Export PNG"),
                    )
                }),
        )
        .child(
            div()
                .text_size(px(10.0))
                .text_color(theme.faint())
                .child("Wheel: zoom · Click: C1 · Right/Shift: C2"),
        );

    // Live Component Value Tuner panel
    let tuner_panel = if show_tuner && !tunables.is_empty() {
        let mut box_el = div()
            .id("spice-tuner-list")
            // It scrolls, so the column would squeeze it to nothing where room is short.
            .flex_none()
            .max_h(px(120.0))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(3.0))
            .px_2()
            .py_1()
            .bg(theme.bg())
            .border_1()
            .border_color(theme.line());
        for comp in &tunables {
            let is_picked = selected_tuners
                .iter()
                .any(|r| r.eq_ignore_ascii_case(&comp.refdes));
            let cur = tuner_overrides
                .iter()
                .find(|(r, _)| r.eq_ignore_ascii_case(&comp.refdes))
                .map(|(_, v)| *v)
                .unwrap_or(comp.nominal);
            let is_tuned = (cur - comp.nominal).abs() / comp.nominal.max(1e-18) > 1e-4;
            let pick_prefix = if is_picked { "▸ " } else { "" };
            let val_lbl = if is_tuned {
                format!(
                    "{pick_prefix}{}: {} {} (×{:.2})",
                    comp.refdes,
                    fmt_eng(cur),
                    comp.unit,
                    cur / comp.nominal
                )
            } else {
                format!("{pick_prefix}{}: {} {}", comp.refdes, fmt_eng(cur), comp.unit)
            };
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(if is_tuned || is_picked { theme.accent() } else { theme.text() })
                        .child(SharedString::from(val_lbl)),
                );
            let mut btns = div().flex().flex_row().gap_1();
            for (lbl, factor_opt) in [
                ("÷2", Some(0.5_f64)),
                ("-10%", Some(0.9)),
                ("Reset", None),
                ("+10%", Some(1.1)),
                ("×2", Some(2.0)),
            ] {
                let ui_btn = state.ui.clone();
                let cb_btn = on_action.clone();
                let refdes = comp.refdes.clone();
                let nominal = comp.nominal;
                btns = btns.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .cursor_pointer()
                        .bg(theme.raise())
                        .border_1()
                        .border_color(theme.line())
                        .text_size(px(9.0))
                        .text_color(theme.dim())
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            {
                                let mut st = ui_btn.borrow_mut();
                                if let Some(factor) = factor_opt {
                                    let prev = st
                                        .tuner_overrides
                                        .iter()
                                        .find(|(r, _)| r.eq_ignore_ascii_case(&refdes))
                                        .map(|(_, v)| *v)
                                        .unwrap_or(nominal);
                                    let next = (prev * factor).max(1e-15);
                                    if let Some(slot) = st
                                        .tuner_overrides
                                        .iter_mut()
                                        .find(|(r, _)| r.eq_ignore_ascii_case(&refdes))
                                    {
                                        slot.1 = next;
                                    } else {
                                        st.tuner_overrides.push((refdes.clone(), next));
                                    }
                                } else {
                                    st.tuner_overrides
                                        .retain(|(r, _)| !r.eq_ignore_ascii_case(&refdes));
                                }
                            }
                            cb_btn(SpiceSimAction::RunSimulation, window, cx);
                        })
                        .child(lbl),
                );
            }
            row = row.child(btns);
            box_el = box_el.child(row);
        }
        Some(box_el)
    } else {
        None
    };

    // Interactive Schematic Node, User-Defined Signal & Picked Current Probe Picker panel
    let probes_panel = if show_probes
        && (!all_nodes.is_empty()
            || !state.user_defined_signals.is_empty()
            || !custom_probes.is_empty())
    {
        let active_set: Vec<String> = if !custom_probes.is_empty() {
            custom_probes.clone()
        } else {
            let mut seeded: Vec<String> = Vec::new();
            for w in &waveforms {
                let base = waveform_base_signal_name(&w.name).trim();
                if !base.is_empty() && !seeded.iter().any(|s| s.eq_ignore_ascii_case(base)) {
                    seeded.push(base.to_string());
                }
            }
            seeded
        };
        let mut strip = div()
            .id("spice-probes-list")
            // It scrolls, so the column would squeeze it to nothing where room is short.
            .flex_none()
            .max_h(px(76.0))
            .overflow_y_scroll()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .bg(theme.bg())
            .border_1()
            .border_color(theme.line())
            .child(
                div()
                    .text_size(px(9.0))
                    .text_color(theme.faint())
                    .child("NODES:"),
            );
        for node in &all_nodes {
            let node_probe = format!("v({node})");
            let is_probed = active_set
                .iter()
                .any(|n| probe_matches_signal(n, &node_probe, &state.user_defined_signals));
            let ui_p = state.ui.clone();
            let cb_p = on_action.clone();
            let node_name = node.clone();
            let seed_active = active_set.clone();
            let uds_for_click = state.user_defined_signals.clone();
            strip = strip.child(
                div()
                    .px(px(5.0))
                    .py(px(1.0))
                    .cursor_pointer()
                    .bg(if is_probed { theme.active() } else { theme.raise() })
                    .border_1()
                    .border_color(if is_probed { theme.accent() } else { theme.line() })
                    .text_size(px(9.0))
                    .text_color(if is_probed { theme.accent() } else { theme.dim() })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        {
                            let mut st = ui_p.borrow_mut();
                            toggle_node_probe_in_list(
                                &mut st.custom_probes,
                                &seed_active,
                                &node_name,
                                &uds_for_click,
                            );
                        }
                        cb_p(SpiceSimAction::RunSimulation, window, cx);
                    })
                    .child(SharedString::from(node_probe)),
            );
        }
        if !state.user_defined_signals.is_empty() {
            strip = strip.child(
                div()
                    .pl_1()
                    .text_size(px(9.0))
                    .text_color(theme.faint())
                    .child("USER:"),
            );
            for expr in &state.user_defined_signals {
                let is_probed = active_set
                    .iter()
                    .any(|n| probe_matches_signal(n, expr, &state.user_defined_signals));
                let ui_p = state.ui.clone();
                let cb_p = on_action.clone();
                let expr_name = expr.clone();
                let seed_active = active_set.clone();
                let uds_for_click = state.user_defined_signals.clone();
                strip = strip.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .cursor_pointer()
                        .bg(if is_probed { theme.active() } else { theme.raise() })
                        .border_1()
                        .border_color(if is_probed { theme.accent() } else { theme.line() })
                        .text_size(px(9.0))
                        .text_color(if is_probed { theme.accent() } else { theme.dim() })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            {
                                let mut st = ui_p.borrow_mut();
                                toggle_user_probe_in_list(
                                    &mut st.custom_probes,
                                    &seed_active,
                                    &expr_name,
                                    &uds_for_click,
                                );
                            }
                            cb_p(SpiceSimAction::RunSimulation, window, cx);
                        })
                        .child(SharedString::from(expr.clone())),
                );
            }
        }
        // Any remaining custom probes (e.g. picked currents like `I(R1)`, `I(V1)`, `I(D1)`)
        // that are not covered by `NODES:` or `USER:` chips, clickable to remove.
        let extra_probes: Vec<String> = active_set
            .iter()
            .filter(|sig| {
                let in_nodes = all_nodes.iter().any(|n| {
                    let np = format!("v({n})");
                    probe_matches_signal(sig, &np, &state.user_defined_signals)
                });
                let in_user = state
                    .user_defined_signals
                    .iter()
                    .any(|u| probe_matches_signal(sig, u, &state.user_defined_signals));
                !in_nodes && !in_user
            })
            .cloned()
            .collect();
        if !extra_probes.is_empty() {
            strip = strip.child(
                div()
                    .ml_1()
                    .text_size(px(9.0))
                    .text_color(theme.faint())
                    .child("PROBED:"),
            );
            for sig in &extra_probes {
                let ui_p = state.ui.clone();
                let cb_p = on_action.clone();
                let sig_name = sig.clone();
                let seed_active = active_set.clone();
                let uds_for_click = state.user_defined_signals.clone();
                strip = strip.child(
                    div()
                        .px(px(5.0))
                        .py(px(1.0))
                        .cursor_pointer()
                        .bg(theme.active())
                        .border_1()
                        .border_color(theme.accent())
                        .text_size(px(9.0))
                        .text_color(theme.accent())
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            {
                                let mut st = ui_p.borrow_mut();
                                if st.custom_probes.is_empty() {
                                    st.custom_probes = seed_active.clone();
                                }
                                st.custom_probes.retain(|p| {
                                    !probe_matches_signal(p, &sig_name, &uds_for_click)
                                });
                                st.pending_current_probes.retain(|p| {
                                    !probe_matches_signal(p, &sig_name, &uds_for_click)
                                });
                            }
                            cb_p(SpiceSimAction::RunSimulation, window, cx);
                        })
                        .child(SharedString::from(format!("{sig} ×"))),
                );
            }
        }
        Some(strip)
    } else {
        None
    };

    let mut legend = div().flex().flex_row().flex_wrap().items_center().gap_2();
    let eligible_waveforms: Vec<(usize, &SpiceWaveform)> = waveforms
        .iter()
        .enumerate()
        .filter(|(_, w)| !smith_active || is_smith_reflection_trace(&w.name))
        .collect();
    if eligible_waveforms.len() > 1 {
        let hidden_indices: Vec<usize> = eligible_waveforms
            .iter()
            .filter_map(|&(i, w)| (!w.visible).then_some(i))
            .collect();
        let visible_indices: Vec<usize> = eligible_waveforms
            .iter()
            .filter_map(|&(i, w)| w.visible.then_some(i))
            .collect();
        let cb_all = on_action.clone();
        let cb_none = on_action.clone();
        legend = legend
            .child(
                div()
                    .px_2()
                    .py(px(2.0))
                    .cursor_pointer()
                    .bg(theme.raise())
                    .border_1()
                    .border_color(theme.line())
                    .text_size(px(10.0))
                    .text_color(theme.dim())
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        for idx in &hidden_indices {
                            cb_all(SpiceSimAction::ToggleTrace(*idx), window, cx);
                        }
                    })
                    .child("All"),
            )
            .child(
                div()
                    .px_2()
                    .py(px(2.0))
                    .cursor_pointer()
                    .bg(theme.raise())
                    .border_1()
                    .border_color(theme.line())
                    .text_size(px(10.0))
                    .text_color(theme.dim())
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        for idx in &visible_indices {
                            cb_none(SpiceSimAction::ToggleTrace(*idx), window, cx);
                        }
                    })
                    .child("None"),
            );
    }
    for (idx, wf) in eligible_waveforms {
        let cb = on_action.clone();
        let mark = if wf.visible { "✓" } else { "○" };
        legend = legend.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_2()
                .py(px(2.0))
                .cursor_pointer()
                .bg(if wf.visible { theme.raise() } else { theme.bg() })
                .border_1()
                .border_color(if wf.visible { rgb(wf.color) } else { theme.line() })
                .text_size(px(10.0))
                .text_color(if wf.visible { theme.text() } else { theme.faint() })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cb(SpiceSimAction::ToggleTrace(idx), window, cx);
                })
                .child(div().w(px(8.0)).h(px(8.0)).bg(if wf.visible { rgb(wf.color) } else { theme.line() }))
                .child(SharedString::from(format!(
                    "{mark} {} ({} pts)",
                    wf.name,
                    wf.y.len()
                ))),
        );
    }

    let step = visible_x_bounds(&waveforms, view_x0, view_x1).map_or(f64::INFINITY, |(a, b, _)| (b - a) / 500.0);
    let has_any_waveforms = !waveforms.is_empty();
    let axis_summary = if smith_active {
        let mut min_f = f64::INFINITY;
        let mut max_f = f64::NEG_INFINITY;
        for w in waveforms
            .iter()
            .filter(|w| w.is_complex() && is_smith_reflection_trace(&w.name))
        {
            for &f in &w.x {
                if f.is_finite() {
                    min_f = min_f.min(f);
                    max_f = max_f.max(f);
                }
            }
        }
        let any_vis = waveforms
            .iter()
            .any(|w| w.visible && w.is_complex() && is_smith_reflection_trace(&w.name));
        if !any_vis {
            Some("No traces selected".to_string())
        } else if min_f.is_finite() && max_f.is_finite() {
            Some(format!(
                "Smith Chart   |   Freq: {}Hz .. {}Hz",
                fmt_eng(min_f),
                fmt_eng(max_f)
            ))
        } else {
            Some("Smith Chart".to_string())
        }
    } else {
        waveform_range_summary_xy(&waveforms, show_phase, view_x0, view_x1, view_y0, view_y1)
            .or_else(|| has_any_waveforms.then(|| "No traces selected".to_string()))
    };
    let op_values = state
        .result
        .as_ref()
        .map(|r| r.op_values.clone())
        .unwrap_or_default();
    let netlist_panel = if show_netlist {
        let effective = state.effective_deck();
        let text = if effective.trim().is_empty() {
            "No SPICE netlist generated yet.".to_string()
        } else {
            effective
        };
        Some(
            div()
                .id("spice-netlist-panel")
                .flex_none()
                .max_h(px(140.0))
                .overflow_y_scroll()
                .px_2()
                .py_1()
                .bg(theme.bg())
                .border_1()
                .border_color(theme.line())
                .text_size(px(10.0))
                .text_color(theme.text())
                .child(SharedString::from(text)),
        )
    } else {
        None
    };
    let console_panel = if show_console {
        let raw = if !state.last_log.trim().is_empty() {
            state.last_log.trim().to_string()
        } else {
            state
                .result
                .as_ref()
                .map(|r| r.raw_log.trim())
                .filter(|s| !s.is_empty())
                .unwrap_or("No ngspice output yet.")
                .to_string()
        };
        Some(
            div()
                .id("spice-console-panel")
                .flex_none()
                .max_h(px(140.0))
                .overflow_y_scroll()
                .px_2()
                .py_1()
                .bg(theme.bg())
                .border_1()
                .border_color(theme.line())
                .text_size(px(10.0))
                .text_color(theme.dim())
                .child(SharedString::from(raw)),
        )
    } else {
        None
    };
    let title = match state
        .source_schematic
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
    {
        Some(name) => format!("SPICE Simulator — {name}"),
        None => "SPICE Simulator (ngspice)".to_string(),
    };
    let running = state.running;
    let outdated_notice = state.outdated_result_notice();
    let empty_hint = state.deck.trim().is_empty() && state.error.is_none() && !running;

    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .bg(theme.overlay_backdrop())
        .child(
            div()
                .w(px(760.0))
                .h(px(540.0))
                .flex()
                .flex_col()
                .bg(theme.panel())
                .border_1()
                .border_color(theme.rule())
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .bg(theme.raise())
                        .border_b_1()
                        .border_color(theme.line())
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .items_center()
                                        .gap_2()
                                        .text_size(px(12.0))
                                        .text_color(theme.text())
                                        .child(
                                            icon(Icon::Simulate)
                                                .size(px(15.0))
                                                .text_color(theme.accent()),
                                        )
                                        .child(SharedString::from(title)),
                                )
                                .child(analysis_bar),
                        )
                        .child(
                            div()
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(theme.dim())
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    cb_close(SpiceSimAction::Close, window, cx);
                                })
                                .child("Esc"),
                        ),
                )
                .child(
                    div()
                        .id("spice-sim-body")
                        .flex_1()
                        .min_h_0()
                        .overflow_y_scroll()
                        .flex()
                        .flex_col()
                        .p_3()
                        .gap_2()
                        .child(tools_bar)
                        .when(show_side_panel, |el| {
                            el.when_some(tuner_panel, |el, p| el.child(p))
                                .when_some(probes_panel, |el, p| el.child(p))
                        })
                        .when_some(outdated_notice, |el, msg| {
                            el.child(
                                div()
                                    .px_2()
                                    .py(px(2.0))
                                    .bg(theme.raise())
                                    .border_1()
                                    .border_color(theme.warn())
                                    .text_size(px(10.0))
                                    .text_color(theme.warn())
                                    .child(SharedString::from(msg)),
                            )
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .border_1()
                                .border_color(theme.line())
                                .child(render_waveform_plot(waveforms, state.ui.clone(), theme)),
                        )
                        .when_some(axis_summary, |el, summary| {
                            el.child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.dim())
                                    .child(SharedString::from(summary)),
                            )
                        })
                        .when(track_cursor, |el| {
                            let mut strip = div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .px_2()
                                .py(px(2.0))
                                .bg(theme.bg())
                                .border_1()
                                .border_color(theme.line());
                            if let Some(tr) = track_readout {
                                let x_unit = track_x_unit(&tr.x_label, tr.is_bode);
                                let x_hdr = format!("Track {}: {}{x_unit}", tr.x_label, fmt_eng_to(tr.x1, step));
                                strip = strip.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.text())
                                        .child(SharedString::from(x_hdr)),
                                );
                                for sig in &tr.signals {
                                    let label = format_track_cursor_signal(sig, tr.is_bode, show_phase);
                                    strip = strip.child(
                                        div()
                                            .text_size(px(10.0))
                                            .text_color(rgb(sig.color))
                                            .child(SharedString::from(label)),
                                    );
                                }
                            } else {
                                strip = strip.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.faint())
                                        .child("Track: hover the plot"),
                                );
                            }
                            el.child(strip)
                        })
                        .when_some(smith_cursor_readout, |el, sro| {
                            let header = format!("Smith C1: {} Hz", fmt_eng(sro.freq_hz));
                            let mut box_el = div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .px_2()
                                .py_1()
                                .bg(theme.bg())
                                .border_1()
                                .border_color(theme.line())
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.text())
                                        .child(SharedString::from(header)),
                                );
                            for sig in &sro.signals {
                                box_el = box_el.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(rgb(sig.color))
                                        .child(SharedString::from(format_smith_cursor_signal(sig))),
                                );
                            }
                            el.child(box_el)
                        })
                        .when_some(cursor_readout, |el, cr| {
                            let inv_str = match cr.inv_dx {
                                Some(inv) if cr.is_bode => format!("   1/|Δf|: {} s", fmt_eng(inv)),
                                Some(inv) => format!("   1/|ΔX|: {} Hz", fmt_eng(inv)),
                                None => String::new(),
                            };
                            let x_unit = if cr.is_bode { " Hz" } else { "" };
                            let header = format!(
                                "C1: {}{x_unit}   C2: {}{x_unit}   ΔX: {}{x_unit}{inv_str}",
                                fmt_eng_to(cr.x1, step),
                                fmt_eng_to(cr.x2, step),
                                fmt_eng_to(cr.dx, step),
                            );
                            let mut box_el = div()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .px_2()
                                .py_1()
                                .bg(theme.bg())
                                .border_1()
                                .border_color(theme.line())
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.text())
                                        .child(SharedString::from(header)),
                                );
                            for sig in &cr.signals {
                                let line = if cr.is_bode {
                                    if let (Some(p1), Some(p2), Some(dp)) = (sig.phase1_deg, sig.phase2_deg, sig.dphase_deg) {
                                        format!(
                                            "{}: {:.2} dB → {:.2} dB (Δ {:+.2} dB)  |  φ {:.1}° → {:.1}° (Δ {:+.1}°)",
                                            sig.name, sig.y1, sig.y2, sig.dy, p1, p2, dp
                                        )
                                    } else {
                                        format!("{}: {:.2} dB → {:.2} dB (Δ {:+.2} dB)", sig.name, sig.y1, sig.y2, sig.dy)
                                    }
                                } else {
                                    format!(
                                        "{}: Y1={}   Y2={}   ΔY={}",
                                        sig.name,
                                        fmt_eng(sig.y1),
                                        fmt_eng(sig.y2),
                                        fmt_eng(sig.dy)
                                    )
                                };
                                box_el = box_el.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(rgb(sig.color))
                                        .child(SharedString::from(line)),
                                );
                            }
                            el.child(box_el)
                        })
                        .when(show_legend, |el| el.child(legend))
                        .when_some(netlist_panel, |el, p| el.child(p))
                        .when_some(console_panel, |el, p| el.child(p))
                        .when(!op_values.is_empty(), |el| {
                            let mut strip = div()
                                .flex()
                                .flex_row()
                                .flex_wrap()
                                .gap_2()
                                .px_2()
                                .py_1()
                                .bg(theme.bg())
                                .border_1()
                                .border_color(theme.line());
                            for (k, v) in op_values.iter().take(8) {
                                strip = strip.child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(theme.info())
                                        .child(SharedString::from(format!("{k} = {}", fmt_eng(*v)))),
                                );
                            }
                            el.child(strip)
                        })
                        .when(empty_hint, |el| {
                            el.child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme.dim())
                                    .child("Click Run Simulation to export and simulate the active schematic."),
                            )
                        })
                        .when_some(export_notice, |el, (ok, msg)| {
                            let col = if ok { theme.ok() } else { theme.danger() };
                            el.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .bg(theme.bg())
                                    .border_1()
                                    .border_color(col)
                                    .text_size(px(10.0))
                                    .text_color(col)
                                    .child(SharedString::from(msg)),
                            )
                        })
                        .when_some(state.warning.clone(), |el, warn| {
                            el.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .bg(theme.bg())
                                    .border_1()
                                    .border_color(theme.warn())
                                    .text_size(px(10.0))
                                    .text_color(theme.warn())
                                    .child(SharedString::from(warn)),
                            )
                        })
                        .when_some(state.error.clone(), |el, err| {
                            el.child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .bg(theme.bg())
                                    .border_1()
                                    .border_color(theme.danger())
                                    .text_size(px(10.0))
                                    .text_color(theme.danger())
                                    .child(SharedString::from(err)),
                            )
                        }),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .bg(theme.raise())
                        .border_t_1()
                        .border_color(theme.line())
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(match state.probe {
                                    SpiceProbe::Ready => theme.ok(),
                                    SpiceProbe::Unavailable => theme.warn(),
                                    _ => theme.dim(),
                                })
                                .child(match state.probe {
                                    SpiceProbe::Ready => "ngspice ready",
                                    SpiceProbe::Unavailable => {
                                        "Repair the Backplane-eCAD runtime to restore ngspice"
                                    }
                                    _ => "Checking ngspice…",
                                }),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap_1()
                                .px_3()
                                .py_1()
                                .bg(if running { theme.danger() } else { theme.accent() })
                                .cursor_pointer()
                                .text_size(px(11.0))
                                .text_color(theme.on_accent())
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    if running {
                                        cb_run(SpiceSimAction::StopSimulation, window, cx);
                                    } else {
                                        cb_run(SpiceSimAction::RunSimulation, window, cx);
                                    }
                                })
                                .child(icon(Icon::Play).size(px(13.0)).text_color(theme.on_accent()))
                                .child(if running { "Stop Simulation" } else { "Run Simulation" }),
                        ),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn annotation_choices_reach_the_engine() {
        let mut d = AnnotateDialogState::default();
        let page = || Some("/root/child".to_string());
        assert_eq!(d.numbering(page()), Numbering { start: 1, ..Default::default() });
        d.scope = AnnotateScope::CurrentSheetOnly;
        d.order = AnnotateOrder::TopToBottom;
        d.numbering = AnnotateNumbering::SheetBased100;
        assert_eq!(d.numbering(page()), Numbering { sheet: page(), by_y: true, reset: true, by_page: true, algo: None, recursive: false, start: 1 });
        d.elsewhere = vec!["power.kicad_sch".into()];
        assert!(d.summary().contains("Undo does not cover: power.kicad_sch"));
    }

    #[test]
    fn ngspice_models_follow_the_selected_runtime() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("runtime with spaces");
        let bin = root.join("bin/ngspice");
        assert!(!spice_command_for(&bin).get_envs().any(|(k, _)| k == "SPICE_SCRIPTS"));
        let scripts = root.join("share/backplane/spice");
        std::fs::create_dir_all(&scripts).unwrap();
        std::fs::write(scripts.join("spinit"), "* startup").unwrap();
        let cmd = spice_command_for(&bin);
        let env = |key: &str| cmd.get_envs().find(|(k, _)| *k == key)
            .and_then(|(_, v)| v).map(PathBuf::from).unwrap();
        assert_eq!(env("SPICE_SCRIPTS"), scripts);
        assert_eq!(env("BP_CM_analog"), root.join("lib/ngspice/analog.cm"));
    }

    #[test]
    fn ngspice_check_starts_only_on_first_open() {
        for ready in [true, false] {
            let mut sim = SpiceSimState::default();
            assert_eq!(sim.probe, SpiceProbe::Idle);
            assert!(sim.open());
            assert_eq!(sim.probe, SpiceProbe::Checking);
            sim.is_open = false;
            assert!(!sim.open());
            sim.is_open = false;
            sim.checked(ready);
            assert!(!sim.is_open);
            assert!(!sim.open());
            assert_eq!(sim.probe, if ready { SpiceProbe::Ready } else { SpiceProbe::Unavailable });
        }
    }

    #[test]
    fn ngspice_runner_executes_tran_ac_dc_and_op_when_installed() {
        if Command::new("ngspice").arg("--version").output().is_err() {
            return;
        }
        // Transient
        let tran = run_ngspice(&default_rc_demo_deck()).unwrap();
        assert_eq!(tran.waveforms.len(), 2);
        assert!(tran.waveforms[0].x.len() > 10);
        assert!(tran.waveforms[1].y.iter().any(|&v| v > 1.0));
        assert!(
            tran.op_values.is_empty(),
            "real .tran run must not populate op_values with timing footers: {:?}",
            tran.op_values
        );
        assert!(waveform_range_summary(&tran.waveforms, true, 0.0, 1.0).is_some());

        // AC sweep & DC sweep via apply_analysis_to_deck
        let ac_base = "* AC RC\nV1 in 0 AC 1\nR1 in out 1k\nC1 out 0 100n\n.end\n";
        let ac = run_ngspice(&apply_analysis_to_deck(ac_base, SpiceAnalysis::AcSweep)).unwrap();
        assert_eq!(ac.waveforms.len(), 1);
        assert!(ac.waveforms[0].x.len() > 20);

        let dc_base = "DC divider\nV1 in 0 3.3\nR1 in out 1k\nR2 out 0 1k\n.end\n";
        let dc = run_ngspice(&apply_analysis_to_deck(dc_base, SpiceAnalysis::DcSweep)).unwrap();
        assert_eq!(dc.waveforms.len(), 2);
        assert!(dc.waveforms[1].y.iter().any(|&v| (v - 1.65).abs() < 0.05));

        let op = run_ngspice(&apply_analysis_to_deck(dc_base, SpiceAnalysis::OperatingPoint)).unwrap();
        assert!(op.op_values.iter().any(|(k, v)| k.contains("out") && (*v - 1.65).abs() < 0.05));
        let branch_hits: Vec<f64> = op
            .op_values
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("v1#branch"))
            .map(|(_, v)| *v)
            .collect();
        assert_eq!(
            branch_hits.len(),
            1,
            "expected exactly one v1#branch entry in {:?}",
            op.op_values
        );
        assert!(
            (branch_hits[0] + 0.00165).abs() < 1e-4,
            "expected v1#branch ~ -1.65 mA, got {}",
            branch_hits[0]
        );
        assert!(
            !op.op_values.iter().any(|(k, _)| k.to_ascii_lowercase().contains("total")),
            "real .op run must not include ngspice timing footers: {:?}",
            op.op_values
        );

        // Bare `.meas` on a real `.tran` run must keep ONLY the measurement (no Total footers).
        let meas_deck = "\
* RC with .meas
V1 in 0 5
R1 in out 1k
R2 out 0 1k
.tran 1u 10u
.print tran v(out)
.meas tran vfinal FIND v(out) AT=10u
.end
";
        let meas_res = run_ngspice(meas_deck).unwrap();
        assert_eq!(meas_res.op_values.len(), 1, "expected only vfinal in {:?}", meas_res.op_values);
        assert!(meas_res.op_values[0].0.eq_ignore_ascii_case("vfinal"));
        assert!((meas_res.op_values[0].1 - 2.5).abs() < 1e-3);

        // 7-resistor chain: bare `.op` and default 6-node `.print op` both capture `v(n7) ≈ 1.0 V`
        // via the `Node Voltage` summary section.
        let chain_bare = "\
* 7-resistor chain
V1 n1 0 7
R1 n1 n2 1k
R2 n2 n3 1k
R3 n3 n4 1k
R4 n4 n5 1k
R5 n5 n6 1k
R6 n6 n7 1k
R7 n7 0 1k
.op
.end
";
        let chain_bare_res = run_ngspice(chain_bare).unwrap();
        assert!(
            chain_bare_res
                .op_values
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("v(n7)") && (*v - 1.0).abs() < 1e-3),
            "expected v(n7) ~ 1.0 V from bare .op in {:?}",
            chain_bare_res.op_values
        );
        let chain_auto_res =
            run_ngspice(&apply_analysis_to_deck(chain_bare, SpiceAnalysis::OperatingPoint))
                .unwrap();
        assert!(
            chain_auto_res
                .op_values
                .iter()
                .any(|(k, v)| k.eq_ignore_ascii_case("v(n7)") && (*v - 1.0).abs() < 1e-3),
            "expected v(n7) ~ 1.0 V with 6-node .print op in {:?}",
            chain_auto_res.op_values
        );
    }

    #[test]
    fn parse_ngspice_output_captures_branch_summary_and_current_first_op_tables() {
        // 1. Exact ngspice `Source\tCurrent` + dashed rule + blank line + `\tv1#branch` summary
        // (both standalone voltage-only `.print op` and summary-before-Index dedup).
        let voltage_only_summary = "\
\tSource\tCurrent
\t------\t-------

\tv1#branch\t-2.50000e-03

Index   v(in)           v(out)
--------------------------------------------------------------------------------
0       5.000000e+00    2.500000e+00
";
        let r0 = parse_ngspice_output(voltage_only_summary);
        assert!(r0.waveforms.is_empty());
        assert!(r0.op_values.iter().any(|(k, v)| k == "v(out)" && (*v - 2.5).abs() < 1e-9));
        let r0_branches: Vec<f64> = r0
            .op_values
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("v1#branch"))
            .map(|(_, v)| *v)
            .collect();
        assert_eq!(r0_branches.len(), 1, "expected v1#branch from summary: {:?}", r0.op_values);
        assert!((r0_branches[0] + 0.0025).abs() < 1e-9);

        let summary_out = "\
\tSource\tCurrent
\t------\t-------

\tv1#branch\t-2.40000e-03

Index   v(in)           v(out)          v1#branch
--------------------------------------------------------------------------------
0       5.000000e+00    2.500000e+00    -2.500000e-03
";
        let r1 = parse_ngspice_output(summary_out);
        assert!(r1.waveforms.is_empty());
        assert!(r1.op_values.iter().any(|(k, v)| k == "v(out)" && (*v - 2.5).abs() < 1e-9));
        let r1_branches: Vec<f64> = r1
            .op_values
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("v1#branch"))
            .map(|(_, v)| *v)
            .collect();
        assert_eq!(r1_branches.len(), 1, "must deduplicate v1#branch: {:?}", r1.op_values);
        assert!((r1_branches[0] + 0.0025).abs() < 1e-9);

        // 2. Current-only / paginated OP table starting with `#branch` or `@dev[i]`.
        let curr_only = "\
Index   v1#branch
--------------------------------------------------------------------------------
0       -2.500000e-03

Index   @r1[i]
--------------------------------------------------------------------------------
0       2.500000e-03
";
        let r2 = parse_ngspice_output(curr_only);
        assert!(r2.waveforms.is_empty());
        assert!(r2.op_values.iter().any(|(k, v)| k == "v1#branch" && (*v + 0.0025).abs() < 1e-9));
        assert!(r2.op_values.iter().any(|(k, v)| k == "@r1[i]" && (*v - 0.0025).abs() < 1e-9));

        // 3. Sweep tables still parse as waveforms, never OP values.
        let sweep_out = "\
Index   v-sweep         v(out)
--------------------------------------------------------------------------------
0       0.000000e+00    0.000000e+00
1       5.000000e+00    2.500000e+00
";
        let r3 = parse_ngspice_output(sweep_out);
        assert_eq!(r3.waveforms.len(), 1);
        assert!(r3.op_values.is_empty());

        // 4. Negative control: `.tran` Initial Transient Solution must NOT leak into `op_values`.
        let tran_out = "\
Initial Transient Solution
--------------------------

Node                                   Voltage
----                                   -------
in                                           5
out                                        2.5
v1#branch                              -0.0025

Index   time            v(out)
--------------------------------------------------------------------------------
0       0.000000e+00    2.500000e+00
1       1.000000e-06    2.500000e+00
";
        let r4 = parse_ngspice_output(tran_out);
        assert_eq!(r4.waveforms.len(), 1);
        assert!(
            r4.op_values.is_empty(),
            "transient Initial Transient Solution must not populate op_values: {:?}",
            r4.op_values
        );

        // 5. Both apply_analysis_to_deck and prepare_schematic_deck (preexisting `.op` without
        // `.print`) emit voltage-source currents alongside node voltages.
        let deck = "DC divider\nV1 in 0 5\nR1 in out 1k\nR2 out 0 1k\n.end\n";
        let op_deck = apply_analysis_to_deck(deck, SpiceAnalysis::OperatingPoint);
        assert!(op_deck.contains(".print op"), "{op_deck}");
        assert!(op_deck.contains("i(V1)"), "{op_deck}");

        let preexisting_op = "DC divider\nV1 in 0 5\nR1 in out 1k\nR2 out 0 1k\n.op\n.end\n";
        let (mode, prepared) = prepare_schematic_deck(preexisting_op, None, SpiceAnalysis::Transient);
        assert_eq!(mode, SpiceAnalysis::OperatingPoint);
        assert!(prepared.contains(".print op"), "{prepared}");
        assert!(prepared.contains("i(V1)"), "{prepared}");
    }

    #[test]
    fn spice_state_default_does_not_seed_demo_deck() {
        let mut sim = SpiceSimState::default();
        assert!(sim.deck.is_empty());
        assert!(sim.source_schematic.is_none());
        assert!(!sim.running);
        sim.set_analysis(SpiceAnalysis::DcSweep);
        assert!(sim.deck.is_empty());
        assert!(run_ngspice(&sim.deck).is_err());
    }

    #[test]
    fn apply_analysis_preserves_subckt_ends_options_and_uses_real_nodes_and_source() {
        let deck = "\
* Real amplifier schematic
.options reltol=1e-4
.subckt opamp_stage inp inn outp
Rint inp outp 10k
.ends opamp_stage
Vbias vdd 0 DC 5
Vin sig_in 0 AC 1 SIN(0 1 1k)
X1 sig_in 0 sig_out opamp_stage
Rload sig_out 0 1k
.end
";
        let dc = apply_analysis_to_deck(deck, SpiceAnalysis::DcSweep);
        assert!(dc.contains(".options reltol=1e-4"), "must keep .options:\n{dc}");
        assert!(dc.contains(".subckt opamp_stage inp inn outp"), "must keep .subckt:\n{dc}");
        assert!(dc.contains(".ends opamp_stage"), "must keep .ends:\n{dc}");
        assert!(dc.contains(".dc Vbias 0 3.3 0.1"), "must sweep real source Vbias:\n{dc}");
        assert!(!dc.contains("V1"), "must not invent V1:\n{dc}");
        assert!(dc.contains("v(vdd)"), "must print real node vdd:\n{dc}");
        assert!(dc.contains("v(sig_in)"), "must print real node sig_in:\n{dc}");
        assert!(dc.contains("v(sig_out)"), "must print real node sig_out:\n{dc}");
        assert!(!dc.contains("v(inp)"), "must not leak subckt internal nodes:\n{dc}");
        assert!(!dc.contains("v(in)"), "must not hardcode demo node in:\n{dc}");

        // AC sweep prefers non-source-driven output node sig_out
        let ac = apply_analysis_to_deck(deck, SpiceAnalysis::AcSweep);
        assert!(ac.contains(".print ac v(sig_out)"), "AC should probe non-driven sig_out:\n{ac}");

        // Passive-only circuit must not invent V1 for DC sweep
        let passive = "* Passive\nR1 n_a n_b 1k\nR2 n_b 0 1k\n.end\n";
        let passive_dc = apply_analysis_to_deck(passive, SpiceAnalysis::DcSweep);
        assert!(!passive_dc.contains(".dc V1"), "must not fabricate V1:\n{passive_dc}");
        assert!(run_ngspice(&passive_dc).is_err());
    }

    // A concurrent fork can briefly inherit a script's writable descriptor,
    // making exec of that file fail with ETXTBSY. Run the fixture from memory.
    #[cfg(unix)]
    fn spice_standin(script: &str) -> Command {
        let mut cmd = Command::new(find_spice_cli(Some(Path::new("/bin/sh"))).unwrap());
        cmd.args(["-c", script, "fake-cli"]);
        cmd
    }

    #[cfg(unix)]
    #[test]
    fn export_schematic_spice_deck_overlays_unsaved_sheets_without_touching_disk() {
        let dir = tempfile::Builder::new()
            .prefix("kicad-spice-test-")
            .tempdir_in(spice_temp_base())
            .unwrap();
        let root_sch = dir.path().join("amp.kicad_sch");
        let saved_body = "(kicad_sch (version 20231120) (text \"SAVED_VALUE\"))\n";
        let unsaved_body = "(kicad_sch (version 20231120) (text \"UNSAVED_LIVE_VALUE\"))\n";
        std::fs::write(&root_sch, saved_body).unwrap();

        // Stand-in CLI that checks --format spice and echoes the input schematic marker into -o
        let script = r#"
out=""
fmt=""
in_file=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    --format) fmt="$2"; shift 2 ;;
    *) in_file="$1"; shift ;;
  esac
done
if [ "$fmt" != "spice" ]; then
  echo "unexpected format: $fmt" >&2
  exit 2
fi
if grep -q "UNSAVED_LIVE_VALUE" "$in_file"; then
  in_dir="$(dirname "$in_file")"
  printf '* Exported live\n.include "%s/models/amp.lib"\nVsrc a 0 3.3\nR1 a b 1k\nR2 b 0 1k\n.end\n' "$in_dir" > "$out"
else
  printf '* Exported saved\nVsrc a 0 1.0\nR1 a b 1k\nR2 b 0 1k\n.end\n' > "$out"
fi
"#;

        let live_deck = export_schematic_spice_deck_in(
            &root_sch,
            &[(root_sch.clone(), unsaved_body.to_string())],
            spice_standin(script),
            &spice_temp_base(),
        )
        .unwrap();
        assert!(live_deck.contains("Exported live"), "expected staged unsaved text: {live_deck}");
        let expected_inc = format!("{}/models/amp.lib", dir.path().display());
        assert!(
            live_deck.contains(&expected_inc),
            "staged .include must resolve back to real project dir {expected_inc}:\n{live_deck}"
        );
        assert!(
            !live_deck.contains("kicad-spice-export-"),
            "must not leave temp staging path in .include:\n{live_deck}"
        );
        assert_eq!(
            std::fs::read_to_string(&root_sch).unwrap(),
            saved_body,
            "staging must never modify the schematic on disk"
        );
    }

    #[test]
    fn extract_signals_handles_f_h_w_k_and_x_params_cleanly() {
        let deck = "\
* Controlled sources, mutual inductance, and X params:
Vsense in 0 1
R1 in 0 1k
F1 out 0 Vsense 2
R2 out 0 1k
H1 h_out 0 Vsense 3
W1 sw_a sw_b Vsense sw_mod
K1 Lpri Lsec 0.99
X1 x_in x_out my_sub params: gain=2 offset=0.1
.end
";
        let (nodes, v_sources) = extract_spice_signals_and_sources(deck);
        assert_eq!(v_sources, vec!["Vsense".to_string()]);
        for expected in ["in", "out", "h_out", "sw_a", "sw_b", "x_in", "x_out"] {
            assert!(nodes.iter().any(|n| n == expected), "missing node {expected} in {nodes:?}");
        }
        for forbidden in ["Vsense", "2", "3", "sw_mod", "Lpri", "Lsec", "0.99", "my_sub", "params:"] {
            assert!(
                !nodes.iter().any(|n| n.eq_ignore_ascii_case(forbidden)),
                "non-node token {forbidden} leaked into {nodes:?}"
            );
        }

        if Command::new("ngspice").arg("--version").output().is_ok() {
            let f_deck = "* CCCS\nVsense in 0 1\nR1 in 0 1k\nF1 out 0 Vsense 2\nR2 out 0 1k\n.end\n";
            let tran = apply_analysis_to_deck(f_deck, SpiceAnalysis::Transient);
            assert!(!tran.contains("v(Vsense)"), "must not print v(Vsense):\n{tran}");
            let res = run_ngspice(&tran).unwrap();
            assert_eq!(res.waveforms.len(), 2, "expected v(in) and v(out) table");
            assert!(res.waveforms[0].x.len() > 10);
        }
    }

    #[cfg(unix)]
    #[test]
    fn export_schematic_spice_deck_preserves_unsaved_sibling_sheets_in_both_orders() {
        let dir = tempfile::Builder::new()
            .prefix("kicad-spice-siblings-")
            .tempdir_in(spice_temp_base())
            .unwrap();
        let sub = dir.path().join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let root_sch = dir.path().join("top.kicad_sch");
        let a_sch = sub.join("a.kicad_sch");
        let b_sch = sub.join("b.kicad_sch");
        std::fs::write(&root_sch, "(kicad_sch)\n").unwrap();
        std::fs::write(&a_sch, "DISK_A\n").unwrap();
        std::fs::write(&b_sch, "DISK_B\n").unwrap();

        let script = r#"
out=""
in_file=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    --format) shift 2 ;;
    *) in_file="$1"; shift ;;
  esac
done
in_dir="$(dirname "$in_file")"
a_txt="$(cat "$in_dir/sub/a.kicad_sch" 2>/dev/null || true)"
b_txt="$(cat "$in_dir/sub/b.kicad_sch" 2>/dev/null || true)"
printf '* %s | %s\nV1 in 0 1\nR1 in 0 1k\n.end\n' "$a_txt" "$b_txt" > "$out"
"#;

        let pair_ab = vec![
            (a_sch.clone(), "LIVE_A".to_string()),
            (b_sch.clone(), "LIVE_B".to_string()),
        ];
        let pair_ba = vec![
            (b_sch.clone(), "LIVE_B".to_string()),
            (a_sch.clone(), "LIVE_A".to_string()),
        ];
        for unsaved in [pair_ab, pair_ba] {
            let deck = export_schematic_spice_deck_in(&root_sch, &unsaved, spice_standin(script), &spice_temp_base()).unwrap();
            assert!(
                deck.contains("LIVE_A") && deck.contains("LIVE_B"),
                "both sibling unsaved markers must survive staging: {deck}"
            );
        }

        // Dirty root alone must still preserve saved sub/a.kicad_sch and sub/b.kicad_sch
        let root_only = vec![(root_sch.clone(), "(kicad_sch (root_dirty))\n".to_string())];
        let deck = export_schematic_spice_deck_in(&root_sch, &root_only, spice_standin(script), &spice_temp_base()).unwrap();
        assert!(
            deck.contains("DISK_A") && deck.contains("DISK_B"),
            "saved sub-sheets must be copied recursively when only root is dirty: {deck}"
        );
    }

    #[test]
    fn prepare_schematic_deck_preserves_original_analysis_across_reruns() {
        let with_print = "* Custom tran\nV1 in 0 3.3\nR1 in out 1k\nC1 out 0 1u\n.tran 1u 20m\n.print tran v(out)\n.end\n";
        let (mode1, deck1) = prepare_schematic_deck(with_print, None, SpiceAnalysis::OperatingPoint);
        assert_eq!(mode1, SpiceAnalysis::Transient);
        assert_eq!(deck1, with_print, "must preserve .tran 1u 20m and .print tran v(out)");

        let no_print = "* Custom tran without print\nV1 in 0 3.3\nR1 in out 1k\nC1 out 0 1u\n.tran 1u 20m\n.end\n";
        let (mode2, deck2) = prepare_schematic_deck(no_print, None, SpiceAnalysis::OperatingPoint);
        assert_eq!(mode2, SpiceAnalysis::Transient);
        assert!(deck2.contains(".tran 1u 20m"), "must keep original .tran 1u 20m:\n{deck2}");
        assert!(!deck2.contains(".tran 10u 1m"), "must not overwrite with default tran:\n{deck2}");
        assert!(deck2.contains(".print tran v(in) v(out)"), "must append missing .print:\n{deck2}");

        // Explicit mode override switches analysis as requested
        let (mode3, deck3) = prepare_schematic_deck(with_print, Some(SpiceAnalysis::DcSweep), SpiceAnalysis::Transient);
        assert_eq!(mode3, SpiceAnalysis::DcSweep);
        assert!(deck3.contains(".dc V1 0 3.3 0.1"), "explicit override must apply:\n{deck3}");
    }

    #[cfg(unix)]
    #[test]
    fn export_schematic_spice_deck_avoids_self_copy_when_schematic_is_in_temp_base() {
        let shared_dir = tempfile::Builder::new()
            .prefix("kicad-spice-selfcopy-")
            .tempdir_in(spice_temp_base())
            .unwrap();
        let root_sch = shared_dir.path().join("scratch.kicad_sch");
        std::fs::write(&root_sch, "DISK_SCRATCH\n").unwrap();

        let script = r#"
out=""
in_file=""
while [ "$#" -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift 2 ;;
    --format) shift 2 ;;
    *) in_file="$1"; shift ;;
  esac
done
printf '* %s\nV1 in 0 1\nR1 in 0 1k\n.end\n' "$(cat "$in_file")" > "$out"
"#;

        // temp_base == root_sch.parent(): without excluding tmp.path(), recursive copy would
        // recurse into kicad-spice-export-*/work forever.
        let deck = export_schematic_spice_deck_in(
            &root_sch,
            &[(root_sch.clone(), "LIVE_SCRATCH".to_string())],
            spice_standin(script),
            shared_dir.path(),
        )
        .unwrap();
        assert!(deck.contains("LIVE_SCRATCH"), "expected live scratch marker: {deck}");
    }

    #[test]
    fn find_ngspice_honors_override_app_bundle_and_windows_console_priority() {
        let tmp = tempfile::Builder::new()
            .prefix("kicad-ngspice-lookup-")
            .tempdir_in(spice_temp_base())
            .unwrap();
        let app_dir = tmp.path().join("App.app/Contents/MacOS");
        let mac_res = tmp.path().join("App.app/Contents/Resources/ngspice/bin");
        let path_dir = tmp.path().join("sysbin");
        std::fs::create_dir_all(&app_dir).unwrap();
        std::fs::create_dir_all(&mac_res).unwrap();
        std::fs::create_dir_all(&path_dir).unwrap();

        let fake_exe = app_dir.join("kicad-blood");
        let mac_ngspice = mac_res.join("ngspice");
        let path_ngspice = path_dir.join("ngspice");
        let custom_ngspice = tmp.path().join("custom-ngspice");
        std::fs::write(&mac_ngspice, "").unwrap();
        std::fs::write(&path_ngspice, "").unwrap();
        std::fs::write(&custom_ngspice, "").unwrap();

        // 1. KICAD_NGSPICE wins over bundle and PATH
        assert_eq!(
            find_ngspice_with(Some(&custom_ngspice), Some(&fake_exe), &[path_dir.clone()], &[], false)
                .unwrap(),
            custom_ngspice.canonicalize().unwrap()
        );

        // 2. Missing KICAD_NGSPICE refuses fallback instead of silently picking another binary
        let missing = tmp.path().join("does-not-exist");
        let err = find_ngspice_with(Some(&missing), Some(&fake_exe), &[path_dir.clone()], &[], false)
            .unwrap_err();
        assert!(err.contains("KICAD_NGSPICE"), "expected KICAD_NGSPICE guidance: {err}");

        // 3. macOS app-relative ../Resources/ngspice/bin/ngspice beats PATH
        assert_eq!(
            find_ngspice_with(None, Some(&fake_exe), &[path_dir.clone()], &[], false).unwrap(),
            mac_ngspice.canonicalize().unwrap()
        );

        // 4. Windows prefers ngspice_con.exe over ngspice.exe
        let win_bin = tmp.path().join("winapp/ngspice/bin");
        std::fs::create_dir_all(&win_bin).unwrap();
        let win_exe = tmp.path().join("winapp/kicad-blood.exe");
        let win_gui = win_bin.join("ngspice.exe");
        let win_con = win_bin.join("ngspice_con.exe");
        std::fs::write(path_dir.join("ngspice.exe"), "").unwrap();
        std::fs::write(&win_gui, "").unwrap();
        assert_eq!(
            find_ngspice_with(None, Some(&win_exe), &[path_dir], &[], true).unwrap(),
            win_gui.canonicalize().unwrap()
        );
        std::fs::write(&win_con, "").unwrap();
        assert_eq!(
            find_ngspice_with(None, Some(&win_exe), &[], &[], true).unwrap(),
            win_con.canonicalize().unwrap()
        );
    }

    #[test]
    fn parse_ngspice_ac_multi_table_extracts_magnitude_and_phase_and_cursors() {
        // Real ngspice -b `.print ac v(out) v(in)` format: whitespace after comma + separate tables per signal.
        let sample = "\
Index   frequency       v(out)
--------------------------------------------------------------------------------
0\t1.000000e+02\t9.900990e-01,\t-9.900990e-02
1\t1.000000e+03\t5.000000e-01,\t-5.000000e-01
2\t1.000000e+04\t9.900990e-03,\t-9.900990e-02
\x0c
Index   frequency       v(in)
--------------------------------------------------------------------------------
0\t1.000000e+02\t1.000000e+00,\t0.000000e+00
1\t1.000000e+03\t1.000000e+00,\t0.000000e+00
2\t1.000000e+04\t1.000000e+00,\t0.000000e+00
";
        let res = parse_ngspice_output(sample);
        assert_eq!(res.waveforms.len(), 2, "must create separate waveforms for v(out) and v(in)");
        assert_eq!(res.waveforms[0].name, "v(out)");
        assert_eq!(res.waveforms[1].name, "v(in)");
        assert!(res.waveforms[0].is_complex());
        assert!(is_bode_plot(&res.waveforms));

        // At 1 kHz: v(out) = 0.5 - j0.5 -> |v| = 1/sqrt(2) (-3.0103 dB), phase = -45 deg.
        let mag_1k = res.waveforms[0].y[1];
        assert!((SpiceWaveform::mag_db(mag_1k) - (-3.0103)).abs() < 1e-3);
        assert!((res.waveforms[0].phase_deg[1] - (-45.0)).abs() < 1e-6);
        assert!((res.waveforms[1].y[1] - 1.0).abs() < 1e-9);

        // Log-frequency cursor at frac=0.5 between 100 Hz and 10 kHz lands on 1 kHz exactly.
        let cr = compute_cursor_readout(&res.waveforms, 0.0, 0.5).unwrap();
        assert!(cr.is_bode);
        assert!((cr.x1 - 100.0).abs() < 1e-6);
        assert!((cr.x2 - 1000.0).abs() < 1e-4);
        assert!((cr.dx - 900.0).abs() < 1e-4);
        assert!((cr.inv_dx.unwrap() - (1.0 / 900.0)).abs() < 1e-9);
        assert_eq!(cr.signals.len(), 2);
        assert!((cr.signals[0].y2 - (-3.0103)).abs() < 1e-3);
        assert!((cr.signals[0].phase2_deg.unwrap() - (-45.0)).abs() < 1e-4);

        // Hiding v(out) leaves only v(in) in cursor readout.
        let mut hidden = res.waveforms.clone();
        hidden[0].visible = false;
        let cr_vis = compute_cursor_readout(&hidden, 0.0, 0.5).unwrap();
        assert_eq!(cr_vis.signals.len(), 1);
        assert_eq!(cr_vis.signals[0].name, "v(in)");
    }

    #[test]
    fn live_ngspice_rc_lowpass_ac_bode_matches_fc_1khz() {
        if find_ngspice().is_err() {
            return;
        }
        // 1 kOhm + 159.15494 nF => fc = 1 / (2*pi*R*C) = 1.000 kHz (-3.01 dB, -45 deg).
        let deck = "\
RC Lowpass AC Test
V1 in 0 DC 0 AC 1
R1 in out 1k
C1 out 0 159.15494n
.ac dec 10 10 100k
.print ac v(out) v(in)
.end
";
        let res = run_ngspice(deck).expect("live ngspice AC sweep should succeed");
        assert_eq!(res.waveforms.len(), 2);
        assert!(is_bode_plot(&res.waveforms));
        // Midpoint in log10(10..100k) is 1000 Hz (frac = 0.5).
        let cr = compute_cursor_readout(&res.waveforms, 0.0, 0.5).unwrap();
        assert!((cr.x2 - 1000.0).abs() < 1.0, "expected 1 kHz, got {}", cr.x2);
        let out_sig = cr.signals.iter().find(|s| s.name == "v(out)").unwrap();
        assert!((out_sig.y2 - (-3.0103)).abs() < 0.05, "expected -3.01 dB, got {}", out_sig.y2);
        assert!(
            (out_sig.phase2_deg.unwrap() - (-45.0)).abs() < 0.5,
            "expected -45 deg, got {:?}",
            out_sig.phase2_deg
        );
    }

    #[test]
    fn bode_cursor_interpolates_in_log_freq_db_and_shortest_arc_phase() {
        // 1-point-per-decade AC sweep: 1 kHz (-3.01017 dB) to 10 kHz (-20.0429 dB).
        // Halfway in log10(f) is 3162.28 Hz (frac=0.75 over 100..10k), where the drawn segment
        // is at the dB midpoint (-11.5265 dB) rather than linear-freq/linear-mag interpolation (-5.02 dB).
        let wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![100.0, 1000.0, 10000.0],
            y: vec![
                10.0_f64.powf(-0.0432 / 20.0),
                10.0_f64.powf(-3.01017 / 20.0),
                10.0_f64.powf(-20.0429 / 20.0),
            ],
            phase_deg: vec![-5.7, 179.0, -179.0],
            color: 0x00ff00,
            visible: true,
        };
        let cr = compute_cursor_readout(&[wf], 0.5, 0.75).unwrap();
        assert!((cr.x2 - 3162.27766).abs() < 0.05, "x2={}", cr.x2);
        let sig = &cr.signals[0];
        let want_db = 0.5 * (-3.01017 + -20.0429);
        assert!(
            (sig.y2 - want_db).abs() < 1e-4,
            "expected display-space dB midpoint {want_db}, got {}",
            sig.y2
        );
        // Phase +179° -> -179° midpoint must stay at ±180°, never interpolating through 0°.
        let p2 = sig.phase2_deg.unwrap();
        assert!(p2.abs() > 179.9, "expected ±180° across wrap, got {p2}");
    }

    #[test]
    fn spice_tuner_and_node_probes_shift_rc_cutoff_live_in_ngspice() {
        assert!((parse_spice_value("1k").unwrap() - 1_000.0).abs() < 1e-9);
        assert!((parse_spice_value("1.5meg").unwrap() - 1_500_000.0).abs() < 1e-6);
        assert!((parse_spice_value("159.15n").unwrap() - 159.15e-9).abs() < 1e-15);
        assert!((parse_spice_value("4.7uF").unwrap() - 4.7e-6).abs() < 1e-12);
        assert!((parse_spice_value("10m").unwrap() - 0.01).abs() < 1e-12);
        assert!(parse_spice_value("{RVAL}").is_none());

        let deck = "\
RC Tuner Test
V1 in 0 DC 0 AC 1
R1 in out 1k
C1 out 0 159.15494n
.subckt dummy a b
R1 a b 50
.ends
.ac dec 10 10 100k
.print ac v(out)
.end
";
        let tunables = extract_tunable_components(deck);
        assert_eq!(tunables.len(), 2, "must skip .subckt R1 and find top-level R1, C1");
        assert_eq!(tunables[0].refdes, "R1");
        assert_eq!(tunables[1].refdes, "C1");

        // Double R1 -> 2k (shifts fc from 1 kHz down to 500 Hz) and add v(in) probe.
        let tuned = apply_tuner_and_probes(
            deck,
            SpiceAnalysis::AcSweep,
            &[("R1".into(), 2_000.0)],
            &["out".into(), "in".into()],
        );
        assert!(tuned.contains("R1 in out 2.0000k"));
        assert!(tuned.contains("R1 a b 50"), ".subckt body must stay untouched");
        assert!(tuned.contains(".print ac v(out)\n"));
        assert!(tuned.contains(".print ac v(in)\n"));

        if find_ngspice().is_ok() {
            let res = run_ngspice(&tuned).expect("live ngspice tuned AC sweep");
            assert_eq!(res.waveforms.len(), 2);
            // At f = 500 Hz (log10(500) over [10..100k] -> frac = (2.69897 - 1.0)/4.0 = 0.42474)
            let frac_500 = (500.0_f64.log10() - 1.0) / 4.0;
            let cr = compute_cursor_readout(&res.waveforms, 0.0, frac_500).unwrap();
            let out_sig = cr.signals.iter().find(|s| s.name == "v(out)").unwrap();
            assert!(
                (out_sig.y2 - (-3.0103)).abs() < 0.08,
                "expected -3.01 dB at 500 Hz after doubling R1, got {}",
                out_sig.y2
            );
        }

        // Regression: replaced `.print ac` drops its `+` continuations while keeping `.print tran` intact.
        let cont_deck = "\
Multi-Print Continuation Test
V1 in 0 DC 0 AC 1
R1 in out 1k
C1 out 0 159.15494n
.ac dec 5 100 10k
.print ac v(out)
+ v(in)
.print tran v(in) v(out)
.end
";
        let pruned = apply_tuner_and_probes(
            cont_deck,
            SpiceAnalysis::AcSweep,
            &[],
            &["out".into()],
        );
        assert!(pruned.contains(".print ac v(out)\n"));
        assert!(!pruned.contains("+ v(in)"), "stale continuation must be dropped: {pruned}");
        assert!(
            pruned.contains(".print tran v(in) v(out)"),
            "other analysis .print card must stay intact: {pruned}"
        );
        if find_ngspice().is_ok() {
            let only_out = run_ngspice(&pruned).expect("ngspice with single pruned probe");
            assert_eq!(only_out.waveforms.len(), 1, "expected only v(out) table");
            assert_eq!(only_out.waveforms[0].name, "v(out)");
        }
    }

    #[test]
    fn spice_csv_export_handles_ac_bode_tran_op_and_non_clobbering_save() {
        // 1. AC Bode CSV exports frequency + mag_db + phase_deg columns for visible waveforms only.
        let ac_res = SpiceRunResult {
            waveforms: vec![
                SpiceWaveform {
                    name: "v(out)".into(),
                    x_label: "frequency".into(),
                    x: vec![100.0, 1000.0],
                    y: vec![1.0, std::f64::consts::FRAC_1_SQRT_2],
                    phase_deg: vec![0.0, -45.0],
                    color: 0x58a6ff,
                    visible: true,
                },
                SpiceWaveform {
                    name: "v(hidden)".into(),
                    x_label: "frequency".into(),
                    x: vec![100.0, 1000.0],
                    y: vec![1.0, 1.0],
                    phase_deg: vec![0.0, 0.0],
                    color: 0xf0883e,
                    visible: false,
                },
            ],
            op_values: vec![],
            raw_log: String::new(),
        };
        let csv = format_spice_csv(&ac_res).unwrap();
        let lines: Vec<&str> = csv.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[0], "frequency,v(out)_mag_db,v(out)_phase_deg");
        assert!(lines[1].contains("0.000000,0.0000"));
        assert!(lines[2].contains("-3.010300,-45.0000"));

        // 2. Non-clobbering save creates `_spice_ac.csv` then `_spice_ac_2.csv`.
        let tmp = tempfile::tempdir().unwrap();
        let p1 = write_spice_csv(tmp.path(), "sallen_key", SpiceAnalysis::AcSweep, &ac_res).unwrap();
        let p2 = write_spice_csv(tmp.path(), "sallen_key", SpiceAnalysis::AcSweep, &ac_res).unwrap();
        assert_eq!(p1.file_name().unwrap(), "sallen_key_spice_ac.csv");
        assert_eq!(p2.file_name().unwrap(), "sallen_key_spice_ac_2.csv");
        assert_eq!(std::fs::read_to_string(&p1).unwrap(), csv);

        // 3. Operating-point fallback exports `node,value` CSV.
        let op_res = SpiceRunResult {
            waveforms: vec![],
            op_values: vec![("v(in)".into(), 5.0), ("v(out)".into(), 2.5)],
            raw_log: String::new(),
        };
        let op_csv = format_spice_csv(&op_res).unwrap();
        assert!(op_csv.starts_with("node,value\n"));
        assert!(op_csv.contains("v(in),5.000000000000e0\n"));

        // 4. Empty result errors cleanly.
        assert!(format_spice_csv(&SpiceRunResult::default()).is_err());
    }

    #[test]
    fn spice_csv_merged_grids_leave_gaps_and_follow_sweep_direction() {
        let trace = |name: &str, x, y, phase_deg| SpiceWaveform {
            name: name.into(), x_label: "x".into(), x, y, phase_deg, visible: true, color: 0,
        };
        let mut run = SpiceRunResult {
            waveforms: vec![
                trace("a", vec![3., 1.], vec![6., 2.], vec![]),
                trace("b", vec![2., 0.], vec![2., 0.], vec![]),
            ],
            ..Default::default()
        };
        let csv = format_spice_csv(&run).unwrap();
        assert_eq!(csv.lines().collect::<Vec<_>>(), [
            "x,a,b",
            "3.000000000000e0,6.000000000000e0,",
            "2.000000000000e0,4.000000000000e0,2.000000000000e0",
            "1.000000000000e0,2.000000000000e0,1.000000000000e0",
            "0.000000000000e0,,0.000000000000e0",
        ]);
        run.waveforms = vec![
            trace("a", vec![100., 1.], vec![10., 1.], vec![90., 0.]),
            trace("b", vec![10.], vec![1.], vec![30.]),
        ];
        let csv = format_spice_csv(&run).unwrap();
        assert_eq!(csv.lines().skip(1).collect::<Vec<_>>(), [
            "1.000000000000e2,20.000000,90.0000,,",
            "1.000000000000e1,10.000000,45.0000,0.000000,30.0000",
            "1.000000000000e0,0.000000,0.0000,,",
        ]);
    }

    #[test]
    fn spice_plot_x_zoom_keeps_anchor_fixed_and_aligns_cursors() {
        // Zooming in by 0.5x around anchor=0.25 keeps display coordinate u=0.25 fixed.
        let (x0, x1) = zoom_x_window(0.0, 1.0, 0.25, 0.5);
        assert!((x0 - 0.125).abs() < 1e-12);
        assert!((x1 - 0.625).abs() < 1e-12);
        assert!(((x0 + 0.25 * (x1 - x0)) - 0.25).abs() < 1e-12);

        // Zooming out past full range clamps cleanly back to 0.0..1.0.
        let (f0, f1) = zoom_x_window(x0, x1, 0.5, 10.0);
        assert_eq!((f0, f1), (0.0, 1.0));

        // On a 2-decade AC Bode plot (100 Hz .. 10 kHz), zooming to [0.5, 1.0] focuses on 1 kHz .. 10 kHz,
        // and cursor at frac=0.5 lands at sqrt(1k * 10k) = 3162.28 Hz with exact log-dB midpoint.
        let wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![100.0, 1000.0, 10000.0],
            y: vec![1.0, 10.0_f64.powf(-3.0 / 20.0), 10.0_f64.powf(-20.0 / 20.0)],
            phase_deg: vec![-5.0, -45.0, -84.0],
            color: 0x58a6ff,
            visible: true,
        };
        let (vmin, vmax, is_bode) = visible_x_bounds(&[wf.clone()], 0.5, 1.0).unwrap();
        assert!(is_bode);
        assert!((vmin - 1000.0).abs() < 1e-6);
        assert!((vmax - 10000.0).abs() < 1e-6);

        let cr = compute_cursor_readout(&[wf], from_view(0.0, 0.5, 1.0), from_view(0.5, 0.5, 1.0)).unwrap();
        assert!((cr.x1 - 1000.0).abs() < 1e-6);
        assert!((cr.x2 - 3162.27766).abs() < 1e-2);
        assert!((cr.signals[0].y1 - (-3.0)).abs() < 1e-4);
        assert!((cr.signals[0].y2 - (-11.5)).abs() < 1e-4);
    }

    #[test]
    fn spice_cursors_stay_where_they_are_while_the_plot_is_zoomed() {
        let (x0, x1) = zoom_x_window(0.0, 1.0, 0.25, 0.5);
        // The cursor under the pointer stays there, another moves along with the curve, or out of sight.
        assert!((to_view(0.25, x0, x1).unwrap() - 0.25).abs() < 1e-12);
        assert!((to_view(0.5, x0, x1).unwrap() - 0.75).abs() < 1e-12);
        assert_eq!(to_view(0.75, x0, x1), None);
        for frac in [0.0, 0.3, 1.0] {
            assert!((to_view(from_view(frac, x0, x1), x0, x1).unwrap() - frac).abs() < 1e-9);
        }
    }

    #[test]
    fn spice_values_have_the_digits_to_tell_them_apart() {
        assert_eq!([fmt_eng(0.0025), fmt_eng(1.5), fmt_eng(150e-9), fmt_eng(-2.2e-12), fmt_eng(0.0)], ["2.50m", "1.500", "150.00n", "-2.20p", "0"]);
        assert_eq!([fmt_eng_to(0.0024860, 1e-8), fmt_eng_to(0.0024870, 1e-8)], ["2.48600m", "2.48700m"]);
        assert_eq!(fmt_eng_to(0.01, 1e-4), "10.00m");
        assert_eq!(fmt_eng_to(12_614.0, 1_300.0), "12.61k");
    }

    #[test]
    fn spice_descending_dc_sweep_cursors_zoom_y_and_csv_order() {
        // Descending DC sweep: X=[3, 2, 1, 0], v(out)=[1.5, 1.0, 0.5, 0.0]
        let wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "v-sweep".into(),
            x: vec![3.0, 2.0, 1.0, 0.0],
            y: vec![1.5, 1.0, 0.5, 0.0],
            phase_deg: vec![],
            color: 0x58a6ff,
            visible: true,
        };
        assert!((sample_waveform_at(&wf.x, &wf.y, 1.5).unwrap() - 0.75).abs() < 1e-12);
        assert!((sample_waveform_at(&wf.x, &wf.y, 3.5).unwrap() - 1.5).abs() < 1e-12);
        assert!((sample_waveform_at(&wf.x, &wf.y, -0.5).unwrap() - 0.0).abs() < 1e-12);

        // At 25% of [0..2] on X=[2, 1, 0], Y=[2, 1, 0], expect 0.5 V; zoom 0.25..0.75 frames [0.5..1.5]
        // even when a 2-point descending segment [2, 0] has no sampled vertex inside [0.5, 1.5].
        let seg = SpiceWaveform {
            name: "v(n)".into(),
            x_label: "v-sweep".into(),
            x: vec![2.0, 0.0],
            y: vec![2.0, 0.0],
            phase_deg: vec![],
            color: 0x58a6ff,
            visible: true,
        };
        let cr = compute_cursor_readout(&[seg.clone()], 0.25, 0.75).unwrap();
        assert!((cr.x1 - 0.5).abs() < 1e-12);
        assert!((cr.signals[0].y1 - 0.5).abs() < 1e-12);
        assert!((cr.signals[0].y2 - 1.5).abs() < 1e-12);
        let (ymin, ymax) = visible_y_bounds(&[seg], 0.5, 1.5, false, true).unwrap();
        assert!((ymin - 0.5).abs() < 1e-12);
        assert!((ymax - 1.5).abs() < 1e-12);

        // CSV preserves raw descending sweep order.
        let res = SpiceRunResult { waveforms: vec![wf], op_values: vec![], raw_log: String::new() };
        let csv = format_spice_csv(&res).unwrap();
        let rows: Vec<&str> = csv.lines().collect();
        assert_eq!(rows.len(), 5);
        assert!(rows[1].starts_with("3.000000000000e0,"));
        assert!(rows[4].starts_with("0.000000000000e0,"));

        // Live ngspice descending DC sweep check when ngspice is installed.
        if find_ngspice().is_ok() {
            let deck = "\
Descending DC Divider
Vbias in 0 1
R1 in out 1k
R2 out 0 1k
.dc Vbias 3 0 -1
.print dc v(out)
.end
";
            let live = run_ngspice(deck).expect("live ngspice descending DC sweep");
            assert_eq!(live.waveforms.len(), 1);
            assert!(live.waveforms[0].x[0] > *live.waveforms[0].x.last().unwrap());
            let cr_live = compute_cursor_readout(&live.waveforms, 0.5, 0.25).unwrap();
            assert!((cr_live.x1 - 1.5).abs() < 1e-6);
            assert!((cr_live.signals[0].y1 - 0.75).abs() < 1e-4);
            assert!((cr_live.x2 - 0.75).abs() < 1e-6);
            assert!((cr_live.signals[0].y2 - 0.375).abs() < 1e-4);
        }
    }

    #[test]
    fn spice_plot_ui_toggles_flip_defaults_cleanly() {
        let state = SpiceSimState::default();
        assert!(!state.toggle_legend());
        assert!(state.toggle_legend());
        assert!(state.toggle_cursors());
        assert!(!state.toggle_cursors());
        assert!(!state.toggle_dotted_secondary());
        assert!(state.toggle_dotted_secondary());
        assert!(!state.toggle_dark_mode_plots());
        assert!(state.toggle_dark_mode_plots());
        assert!(state.toggle_probes());
        assert!(!state.toggle_probes());
        assert!(state.toggle_tuner());
        assert!(!state.toggle_tuner());
        assert!(state.toggle_netlist());
        assert!(!state.toggle_netlist());
        assert!(state.toggle_console());
        assert!(!state.toggle_console());

        // `export_csv` refuses when no results exist, then writes CSV + updates notice when populated.
        assert!(state.export_csv().is_err());
        let tmp = tempfile::tempdir().unwrap();
        let mut with_res = SpiceSimState::default();
        with_res.source_schematic = Some(tmp.path().join("divider.kicad_sch"));
        with_res.analysis = SpiceAnalysis::OperatingPoint;
        with_res.result = Some(SpiceRunResult {
            waveforms: vec![],
            op_values: vec![("v(out)".into(), 2.5)],
            raw_log: "Operating point\n".into(),
        });
        let csv_path = with_res.export_csv().expect("export_csv writes file");
        assert!(csv_path.is_file());
        let body = std::fs::read_to_string(&csv_path).unwrap();
        assert!(body.contains("v(out)"));
        assert!(matches!(
            &with_res.ui.borrow().export_notice,
            Some((true, msg)) if msg.contains(&csv_path.display().to_string())
        ));

        // Current-trace detection for `dotted_secondary` and expression-aware signal units.
        assert!(is_current_trace("i(v1)"));
        assert!(is_current_trace("I(R1)"));
        assert!(is_current_trace("I(V1) - I(V2)"));
        assert!(is_current_trace("I(V1) + I(V2)"));
        assert!(is_current_trace("v1#branch"));
        assert!(is_current_trace("@r1[i]"));
        assert!(is_current_trace("@m1[id]"));
        assert!(is_current_trace("@q1[ic]"));
        assert!(is_current_trace("@d1[id]"));
        assert!(!is_current_trace("@r1[p]"));
        assert!(!is_current_trace("@m1[gm]"));
        assert!(!is_current_trace("@m1[vgs]"));
        assert!(!is_current_trace("@r1[resistance]"));
        assert!(!is_current_trace("v(out)"));
        assert!(!is_current_trace("I(V1)*V(/in)"));
        assert!(!is_current_trace("V(/in)*v1#branch"));
        assert!(!is_current_trace("v(in)+i(V1)"));
        assert_eq!(track_signal_unit("V(/in)"), "V");
        assert_eq!(track_signal_unit("V(/Ain)"), "V");
        assert_eq!(track_signal_unit("V(/clk)"), "V");
        assert_eq!(track_signal_unit("V(a*b)"), "V");
        assert_eq!(track_signal_unit("V(in) - V(out)"), "V");
        assert_eq!(track_signal_unit("I(V1)"), "A");
        assert_eq!(track_signal_unit("I(V1) - I(V2)"), "A");
        assert_eq!(track_signal_unit("I(V1) + I(V2)"), "A");
        assert_eq!(track_signal_unit("v1#branch"), "A");
        assert_eq!(track_signal_unit("@r1[i]"), "A");
        assert_eq!(track_signal_unit("@m1[id]"), "A");
        assert_eq!(track_signal_unit("@q1[ic]"), "A");
        assert_eq!(track_signal_unit("@r1[p]"), "");
        assert_eq!(track_signal_unit("@m1[gm]"), "");
        assert_eq!(track_signal_unit("@m1[vgs]"), "");
        assert_eq!(track_signal_unit("@r1[resistance]"), "");
        assert_eq!(track_signal_unit("V(/in)*I(V1)"), "");
        assert_eq!(track_signal_unit("I(V1)*V(/in)"), "");
        assert_eq!(track_signal_unit("V(/out)/V(/in)"), "");
        assert_eq!(track_signal_unit("v(out)^2"), "");
        assert_eq!(track_signal_unit("v(in) > 2"), "");
        assert_eq!(track_signal_unit("v(in)+i(V1)"), "");
        assert_eq!(track_signal_unit("out*2"), "");
        assert_eq!(track_signal_unit("V(/in)*I(V1) [V2=1.000]"), "");

        // Fresh workbook `trace_type` classification (`SPT_POWER` = 272 on TRAN, `SPT_CURRENT` = 258).
        let mut pwr_sim = SpiceSimState::default();
        pwr_sim.analysis = SpiceAnalysis::Transient;
        pwr_sim.apply_user_defined_signals("V(/in)*I(V1); I(V1)*V(/in); I(V1)-I(V2)").unwrap();
        pwr_sim.ui.borrow_mut().custom_probes = vec![
            "V(/in)*I(V1)".into(),
            "I(V1)*V(/in)".into(),
            "I(V1)-I(V2)".into(),
        ];
        let pwr_wbk: serde_json::Value = serde_json::from_str(&pwr_sim.save_workbook_json()).unwrap();
        let pwr_traces = pwr_wbk["tabs"][0]["traces"].as_array().unwrap();
        assert_eq!(pwr_traces.len(), 3);
        assert_eq!(pwr_traces[0]["trace_type"], 0x0110, "V(/in)*I(V1) -> SPT_POWER | TRAN (272)");
        assert_eq!(pwr_traces[1]["trace_type"], 0x0110, "I(V1)*V(/in) -> SPT_POWER | TRAN (272)");
        assert_eq!(pwr_traces[2]["trace_type"], 0x0102, "I(V1)-I(V2) -> SPT_CURRENT | TRAN (258)");

        // `effective_deck()` reflects tuned component values and custom probes while keeping
        // `state.deck` nominal for tuner extraction.
        let mut tuned = SpiceSimState::default();
        tuned.analysis = SpiceAnalysis::Transient;
        tuned.deck = "Divider\nV1 in 0 PULSE(0 5 0 1n 1n 5u 10u)\nR1 in out 1k\nR2 out 0 1k\n.tran 1u 10u\n.print tran v(in) v(out)\n.end\n".into();
        tuned.ui.borrow_mut().tuner_overrides.push(("R1".into(), 2_000.0));
        tuned.ui.borrow_mut().custom_probes.push("out".into());
        let eff = tuned.effective_deck();
        assert!(eff.contains("R1 in out 2.0000k"), "effective deck missing tuned R1:\n{eff}");
        assert!(eff.contains(".print tran v(out)"), "effective deck missing probe:\n{eff}");
        assert!(!eff.contains("v(in)"), "effective deck should only probe v(out):\n{eff}");
        assert!(tuned.deck.contains("R1 in out 1k"), "nominal deck must stay untouched");

        // Switching schematic root clears tuner overrides, custom probes, deck, and last_log.
        tuned.source_schematic = Some(PathBuf::from("/tmp/a.kicad_sch"));
        tuned.last_log = "old log".into();
        assert!(!tuned.switch_root(Some(PathBuf::from("/tmp/a.kicad_sch"))));
        assert_eq!(tuned.tuner_overrides().len(), 1);
        assert!(tuned.switch_root(Some(PathBuf::from("/tmp/b.kicad_sch"))));
        assert!(tuned.tuner_overrides().is_empty());
        assert!(tuned.custom_probes().is_empty());
        assert!(tuned.deck.is_empty());
        assert!(tuned.last_log.is_empty());
    }

    #[test]
    fn spice_cancel_and_failure_console_log() {
        if find_ngspice().is_err() {
            return;
        }
        // 1a. Failing deck (unknown subcircuit -> non-zero exit): `combined_log` / `last_log`
        // captures stderr error text even though `result` is `Err`.
        let bad_deck = "Bad Deck\nV1 in 0 DC 5\nX1 in 0 nonexistent_subckt_xyz\n.op\n.end\n";
        let outcome = run_ngspice_cancellable(bad_deck, None, None);
        assert!(outcome.result.is_err(), "expected Err, got {outcome:?}");
        assert!(!outcome.cancelled);
        assert!(
            outcome.combined_log.to_ascii_lowercase().contains("error")
                || outcome.combined_log.to_ascii_lowercase().contains("subckt"),
            "expected stderr error text in combined_log, got:\n{}",
            outcome.combined_log
        );
        let mut st = SpiceSimState::default();
        st.set_run_outcome(outcome);
        assert!(st.error.is_some());
        assert!(!st.last_log.trim().is_empty());

        // 1b. Warning on exit-0 deck: stderr warnings are preserved in `combined_log` while
        // stdout still parses cleanly.
        let warn_deck = "Warn Deck\nV1 in 0 DC 5\nR1 in out 1k\nR2 out 0 1k\n.op\n.print tran v(out)\n.end\n";
        let warn_out = run_ngspice_cancellable(warn_deck, None, None);
        assert!(
            warn_out.combined_log.to_ascii_lowercase().contains("stderr")
                || warn_out.combined_log.to_ascii_lowercase().contains("no tran"),
            "expected stderr warning in combined_log, got:\n{}",
            warn_out.combined_log
        );

        // 2. Cooperative cancellation kills and reaps a long transient run promptly.
        // One million steps keeps the solver busy past the 60 ms stop without
        // overflowing its output allocation on macOS before the run begins.
        let slow_deck = "Slow Tran\nV1 in 0 SIN(0 5 1k)\nR1 in out 1k\nC1 out 0 1u\n.tran 1n 1m\n.print tran v(out)\n.end\n";
        let cancel = SpiceCancel::new();
        let cancel_bg = cancel.clone();
        let stopper = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            cancel_bg.cancel();
        });
        let started = std::time::Instant::now();
        let stopped = run_ngspice_cancellable(slow_deck, None, Some(&cancel));
        let elapsed = started.elapsed();
        let _ = stopper.join();
        assert!(stopped.cancelled, "expected cancelled=true, got {stopped:?}");
        assert!(stopped.result.is_err());
        assert!(elapsed < Duration::from_secs(5), "cancellation took too long: {elapsed:?}");

        // 3. Dropping `SpiceRunGuard` synchronously kills and reaps the child even if the
        // polling thread hasn't woken up yet.
        let mut guard = SpiceRunGuard::default();
        let drop_cancel = SpiceCancel::new();
        guard.set(drop_cancel.clone());
        let handle = std::thread::spawn(move || {
            run_ngspice_cancellable(slow_deck, None, Some(&drop_cancel))
        });
        std::thread::sleep(Duration::from_millis(60));
        let drop_start = std::time::Instant::now();
        drop(guard);
        let drop_outcome = handle.join().expect("join drop-cancelled run");
        assert!(drop_outcome.cancelled, "drop should cancel run: {drop_outcome:?}");
        assert!(drop_start.elapsed() < Duration::from_secs(5));

        // 4. Pre-cancelled token never spawns ngspice and returns immediately.
        let pre = SpiceCancel::new();
        pre.cancel();
        let pre_out = run_ngspice_cancellable(slow_deck, None, Some(&pre));
        assert!(pre_out.cancelled);
        assert!(pre_out.combined_log.is_empty());
    }

    #[test]
    fn spice_plot_png_export_renders_dark_light_bode_and_non_clobbering_files() {
        // Empty waveforms are refused; single-point waveforms render a centered marker PNG.
        assert!(render_spice_plot_png(&[], true, true, true, true, 0.0, 1.0, None, 400, 200).is_err());
        let one_pt = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "time".into(),
            x: vec![0.0],
            y: vec![1.0],
            phase_deg: vec![],
            color: 0xFF0000,
            visible: true,
        };
        let one_pt_png =
            render_spice_plot_png(&[one_pt], true, true, true, true, 0.0, 1.0, None, 400, 200)
                .expect("single-point waveform renders marker PNG");
        assert!(one_pt_png.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Transient + current trace: dark vs light background, legend, axis labels, and trace pixels.
        let wf_v = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "time".into(),
            x: vec![0.0, 1e-3, 2e-3],
            y: vec![0.0, 2.5, 5.0],
            phase_deg: vec![],
            color: 0xFF2244,
            visible: true,
        };
        let wf_i = SpiceWaveform {
            name: "v1#branch".into(),
            x_label: "time".into(),
            x: vec![0.0, 1e-3, 2e-3],
            y: vec![0.0, 1.0, 2.0],
            phase_deg: vec![],
            color: 0x22DD66,
            visible: true,
        };
        let dark_png = render_spice_plot_png(
            &[wf_v.clone(), wf_i.clone()],
            true,
            true,
            true,
            true,
            0.0,
            1.0,
            Some((0.25, 0.75)),
            400,
            240,
        )
        .expect("dark PNG");
        assert!(dark_png.starts_with(b"\x89PNG\r\n\x1a\n"));
        let dark_img = image::load_from_memory(&dark_png).expect("decode dark PNG").to_rgba8();
        assert_eq!(dark_img.dimensions(), (400, 240));
        assert_eq!(dark_img.get_pixel(0, 0).0, [0x15, 0x18, 0x1E, 255]);
        assert!(
            dark_img.pixels().any(|p| p.0 == [0xFF, 0x22, 0x44, 255]),
            "expected primary trace color in dark PNG"
        );
        // Legend swatch should appear in the top margin when `show_legend == true`.
        let legend_swatch_present = (12..20u32)
            .any(|y| (50..140u32).any(|x| dark_img.get_pixel(x, y).0 == [0xFF, 0x22, 0x44, 255]));
        assert!(legend_swatch_present, "expected legend swatch in top margin");

        let light_png = render_spice_plot_png(
            &[wf_v.clone()],
            true,
            false,
            false,
            false,
            0.1,
            0.9,
            None,
            400,
            240,
        )
        .expect("light PNG");
        let light_img = image::load_from_memory(&light_png).expect("decode light PNG").to_rgba8();
        assert_eq!(light_img.get_pixel(0, 0).0, [0xFF, 0xFF, 0xFF, 255]);

        // Zoom clipping test: two visible traces x=0..10 (y=x and y=0), zoomed to x=4..6.
        // Neither sample is inside [4, 6], yet the clipped diagonal must enter at y=4 and exit at y=6.
        let diag = SpiceWaveform {
            name: "v(diag)".into(),
            x_label: "time".into(),
            x: vec![0.0, 10.0],
            y: vec![0.0, 10.0],
            phase_deg: vec![],
            color: 0xFF00AA,
            visible: true,
        };
        let zero = SpiceWaveform {
            name: "v(zero)".into(),
            x_label: "time".into(),
            x: vec![0.0, 10.0],
            y: vec![0.0, 0.0],
            phase_deg: vec![],
            color: 0x00AAFF,
            visible: true,
        };
        let zoom_png = render_spice_plot_png(
            &[diag, zero],
            false,
            false,
            false,
            true,
            0.4,
            0.6,
            None,
            400,
            240,
        )
        .expect("zoomed PNG");
        let zoom_img = image::load_from_memory(&zoom_png).expect("decode zoomed PNG").to_rgba8();
        // Find the leftmost and rightmost painted diagonal pixels and verify their Y fractions:
        // y_bounds = [0, 6], pad_t = 22, pad_b = 40 -> ph = 178.
        // At left edge, y=4 -> py = 22 + (1 - 4/6)*178 ≈ 81; at right edge, y=6 -> py = 22.
        let mut diag_pts: Vec<(u32, u32)> = Vec::new();
        for y in 20..205u32 {
            for x in 40..395u32 {
                if zoom_img.get_pixel(x, y).0 == [0xFF, 0x00, 0xAA, 255] {
                    diag_pts.push((x, y));
                }
            }
        }
        assert!(!diag_pts.is_empty(), "expected diagonal pixels in zoomed PNG");
        let min_x_px = diag_pts.iter().map(|&(x, _)| x).min().unwrap();
        let max_x_px = diag_pts.iter().map(|&(x, _)| x).max().unwrap();
        let left_y_hits: Vec<u32> = diag_pts.iter().filter(|&&(x, _)| x == min_x_px).map(|&(_, y)| y).collect();
        let right_y_hits: Vec<u32> = diag_pts.iter().filter(|&&(x, _)| x == max_x_px).map(|&(_, y)| y).collect();
        assert!(
            left_y_hits.iter().any(|&y| (y as i32 - 81).abs() <= 2),
            "expected diagonal entry near y=81 at left clip edge (x={min_x_px}), got {left_y_hits:?}"
        );
        assert!(
            right_y_hits.iter().any(|&y| (y as i32 - 22).abs() <= 2),
            "expected diagonal exit near y=22 at right clip edge (x={max_x_px}), got {right_y_hits:?}"
        );

        // Flat bottom segment at `min_y` (0/5V square wave) must be painted along `pad_t + ph` (y=200).
        let sq = SpiceWaveform {
            name: "v(in)".into(),
            x_label: "time".into(),
            x: vec![0.0, 1e-3, 1.001e-3, 2e-3],
            y: vec![0.0, 0.0, 5.0, 5.0],
            phase_deg: vec![],
            color: 0x33CCFF,
            visible: true,
        };
        let sq_png = render_spice_plot_png(&[sq], false, false, false, true, 0.0, 1.0, None, 400, 240)
            .expect("square wave PNG");
        let sq_img = image::load_from_memory(&sq_png).unwrap().to_rgba8();
        let bottom_hits = (0..400u32)
            .filter(|&x| sq_img.get_pixel(x, 200).0 == [0x33, 0xCC, 0xFF, 255])
            .count();
        assert!(bottom_hits >= 50, "expected flat 0V trace along bottom edge y=200, got {bottom_hits} px");

        // Zoomed Bode (10 Hz..1 MHz, view 0.44..0.56 contains no whole decade) must still paint
        // frequency labels in the bottom margin.
        let bode_zoom_wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![10.0, 100.0, 1e3, 1e4, 1e5, 1e6],
            y: vec![1.0, 0.99, 0.7, 0.1, 0.01, 0.001],
            phase_deg: vec![-1.0, -5.0, -45.0, -85.0, -89.0, -90.0],
            color: 0x58A6FF,
            visible: true,
        };
        let bz_png = render_spice_plot_png(
            &[bode_zoom_wf],
            true,
            true,
            true,
            true,
            0.44,
            0.56,
            None,
            600,
            300,
        )
        .expect("zoomed Bode PNG");
        let bz_img = image::load_from_memory(&bz_png).unwrap().to_rgba8();
        let x_label_px = (262..295u32)
            .flat_map(|y| (0..600u32).map(move |x| (x, y)))
            .filter(|&(x, y)| bz_img.get_pixel(x, y).0 == [0xC9, 0xD1, 0xD9, 255])
            .count();
        assert!(x_label_px >= 20, "expected zoomed Bode X frequency labels, got {x_label_px} fg pixels");

        // Sparse dotted current trace zoomed to 0.7..0.9 must still draw dashes across the viewport.
        let sparse_i = SpiceWaveform {
            name: "i(V1)".into(),
            x_label: "time".into(),
            x: vec![0.0, 10.0],
            y: vec![0.0, 10.0],
            phase_deg: vec![],
            color: 0x00FF55,
            visible: true,
        };
        let sparse_i_png = render_spice_plot_png(
            &[sparse_i],
            false,
            false,
            true,
            true,
            0.7,
            0.9,
            None,
            400,
            240,
        )
        .expect("sparse dotted current PNG");
        let sparse_i_img = image::load_from_memory(&sparse_i_png).unwrap().to_rgba8();
        let current_px_count = sparse_i_img
            .pixels()
            .filter(|p| p.0 == [0x00, 0xFF, 0x55, 255])
            .count();
        assert!(
            current_px_count >= 50,
            "expected visible dashed current pixels in zoomed 0.7..0.9 viewport, got {current_px_count}"
        );

        // Six 24+ char trace names at 800 px must wrap to a second legend row so the 6th swatch
        // appears below the first row and never clips off the right edge.
        let six_long: Vec<SpiceWaveform> = (0..6)
            .map(|i| SpiceWaveform {
                name: format!("v(/Amplifier/OUTPUT_CHANNEL_{i})"),
                x_label: "time".into(),
                x: vec![0.0, 1e-3],
                y: vec![0.0, (i + 1) as f64],
                phase_deg: vec![],
                color: [0xFF1111, 0x11FF11, 0x1111FF, 0xFFFF11, 0xFF11FF, 0x11FFFF][i],
                visible: true,
            })
            .collect();
        let wrap_png = render_spice_plot_png(
            &six_long,
            false,
            true,
            false,
            true,
            0.0,
            1.0,
            None,
            800,
            300,
        )
        .expect("wrapped legend PNG");
        let wrap_img = image::load_from_memory(&wrap_png).unwrap().to_rgba8();
        let sixth_swatch_in_second_row = (22..55u32)
            .any(|y| (50..760u32).any(|x| wrap_img.get_pixel(x, y).0 == [0x11, 0xFF, 0xFF, 255]));
        assert!(
            sixth_swatch_in_second_row,
            "expected 6th long trace legend swatch wrapped onto row 2+ inside width"
        );

        // Bode AC sweep with phase wrap.
        let bode_wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![10.0, 100.0, 1000.0, 10_000.0],
            y: vec![1.0, 0.9, 0.5, 0.1],
            phase_deg: vec![-5.0, -45.0, -175.0, 175.0],
            color: 0x58A6FF,
            visible: true,
        };
        let bode_png = render_spice_plot_png(
            &[bode_wf],
            true,
            true,
            true,
            true,
            0.0,
            1.0,
            None,
            400,
            240,
        )
        .expect("bode PNG");
        assert!(bode_png.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Non-clobbering atomic save via `SpiceSimState::export_png`, preserving `result_analysis`
        // even after `set_analysis` switches dropdown without re-running.
        let tmp = tempfile::tempdir().unwrap();
        let mut st = SpiceSimState::default();
        assert!(st.export_png().is_err());
        st.source_schematic = Some(tmp.path().join("amp.kicad_sch"));
        st.analysis = SpiceAnalysis::Transient;
        st.set_run_result(Ok(SpiceRunResult {
            waveforms: vec![wf_v],
            op_values: vec![],
            raw_log: String::new(),
        }));
        st.set_analysis(SpiceAnalysis::AcSweep);
        let p1 = st.export_png().expect("first PNG export");
        let p2 = st.export_png().expect("second PNG export");
        assert_ne!(p1, p2);
        assert!(p1.is_file() && p2.is_file());
        assert!(p1.file_name().unwrap().to_str().unwrap().ends_with("_spice_tran.png"));
        assert!(p2.file_name().unwrap().to_str().unwrap().ends_with("_spice_tran_2.png"));
        assert!(matches!(
            &st.ui.borrow().export_notice,
            Some((true, msg)) if msg.contains(&p2.display().to_string())
        ));
    }

    #[test]
    fn spice_op_all_digit_nodes_and_op_plus_tran_parse_cleanly() {
        // Synthetic check for all-digit `V(2)` summary lines merging with indexed `.print op v(2)`.
        let synth = "\
Operating point
Node\tVoltage
----\t-------
\tV(1)\t5.000000e+00
\tV(2)\t2.500000e+00

Source\tCurrent
------\t-------

\tv1#branch\t-2.500000e-03

Index   v(1)            v(2)            v1#branch
--------------------------------------------------------------------------------
0\t5.000000e+00\t2.500000e+00\t-2.500000e-03
";
        let res = parse_ngspice_output(synth);
        assert_eq!(res.op_values.len(), 3, "unexpected op_values: {:?}", res.op_values);
        assert!(res.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v(1)") && (*v - 5.0).abs() < 1e-9));
        assert!(res.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v(2)") && (*v - 2.5).abs() < 1e-9));
        assert!(res.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v1#branch") && (*v + 2.5e-3).abs() < 1e-9));

        if find_ngspice().is_ok() {
            // Live ngspice #1: all-digit nodes (bare `.op` and `.print op v(1) v(2) i(v1)`).
            for extra in ["", ".print op v(1) v(2) i(v1)\n"] {
                let deck = format!(
                    "Numeric Divider\nV1 1 0 DC 5\nR1 1 2 1k\nR2 2 0 1k\n.op\n{extra}.end\n"
                );
                let live = run_ngspice(&deck).expect("live ngspice numeric divider");
                assert_eq!(
                    live.op_values.len(),
                    3,
                    "extra={extra:?} got op_values={:?}",
                    live.op_values
                );
                assert!(live.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v(1)") && (*v - 5.0).abs() < 1e-4));
                assert!(live.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v(2)") && (*v - 2.5).abs() < 1e-4));
                assert!(live.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v1#branch") && (*v + 2.5e-3).abs() < 1e-6));
            }

            // Live ngspice #2: `.op` + `.tran` + `.print tran` (7-resistor chain).
            let chain = "\
Mixed OP and Tran
V1 n1 0 DC 7
R1 n1 n2 1k
R2 n2 n3 1k
R3 n3 n4 1k
R4 n4 n5 1k
R5 n5 n6 1k
R6 n6 n7 1k
R7 n7 0 1k
.op
.tran 1u 10u
.print tran v(n7)
.end
";
            let live_mixed = run_ngspice(chain).expect("live ngspice .op + .tran");
            assert_eq!(live_mixed.waveforms.len(), 1);
            let n1_hits: Vec<f64> = live_mixed
                .op_values
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("v(n1)"))
                .map(|(_, v)| *v)
                .collect();
            let n7_hits: Vec<f64> = live_mixed
                .op_values
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("v(n7)"))
                .map(|(_, v)| *v)
                .collect();
            let br_hits: Vec<f64> = live_mixed
                .op_values
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("v1#branch"))
                .map(|(_, v)| *v)
                .collect();
            assert_eq!(n1_hits.len(), 1, "op_values={:?}", live_mixed.op_values);
            assert_eq!(n7_hits.len(), 1, "op_values={:?}", live_mixed.op_values);
            assert_eq!(br_hits.len(), 1, "op_values={:?}", live_mixed.op_values);
            assert!((n1_hits[0] - 7.0).abs() < 1e-4);
            assert!((n7_hits[0] - 1.0).abs() < 1e-4);
            assert!((br_hits[0] + 1.0e-3).abs() < 1e-6);

            // Live ngspice #3: long hierarchical net names (>15 chars) across multiple `.print`
            // groups and continuation pages must never merge into one trace.
            let long_tran = "\
Long Hierarchical Tran
V1 /Amplifier/IN 0 PULSE(0 6 0 1u 1u 30u 60u)
R1 /Amplifier/IN /Amplifier/OUT_1 1k
R2 /Amplifier/OUT_1 /Amplifier/OUT_2 1k
R3 /Amplifier/OUT_2 /Amplifier/OUT_3 1k
R4 /Amplifier/OUT_3 /Amplifier/OUT_4 1k
R5 /Amplifier/OUT_4 /Amplifier/OUT_5 1k
R6 /Amplifier/OUT_5 /Amplifier/OUT_6 1k
R7 /Amplifier/OUT_6 0 1k
.tran 1u 70u
.print tran v(/Amplifier/OUT_1) v(/Amplifier/OUT_2) v(/Amplifier/OUT_3) v(/Amplifier/OUT_4) v(/Amplifier/OUT_5) v(/Amplifier/OUT_6)
.end
";
            let live_long_tran = run_ngspice(long_tran).expect("live ngspice long tran");
            assert_eq!(
                live_long_tran.waveforms.len(),
                6,
                "expected 6 distinct waveforms, got {:?}",
                live_long_tran.waveforms.iter().map(|w| (&w.name, w.x.len())).collect::<Vec<_>>()
            );
            let expected_len = live_long_tran.waveforms[0].x.len();
            assert!(expected_len >= 60, "expected paginated >=60 points, got {expected_len}");
            for (i, wf) in live_long_tran.waveforms.iter().enumerate() {
                assert_eq!(wf.name, format!("v(/Amplifier/OUT_{})", i + 1));
                assert_eq!(wf.x.len(), expected_len, "waveform {} point count mismatch", wf.name);
            }

            // Live ngspice #4: long hierarchical net names in `.print op` must NOT be misread
            // as sweep waveforms and must populate full untruncated OP values.
            let long_op = "\
Long Hierarchical OP
V1 /Amplifier/IN 0 DC 6
R1 /Amplifier/IN /Amplifier/OUT_LEFT 1k
R2 /Amplifier/OUT_LEFT /Amplifier/OUT_RIGHT 1k
R3 /Amplifier/OUT_RIGHT 0 1k
.op
.print op v(/Amplifier/IN) v(/Amplifier/OUT_LEFT) v(/Amplifier/OUT_RIGHT) i(V1)
.end
";
            let live_long_op = run_ngspice(long_op).expect("live ngspice long op");
            assert!(
                live_long_op.waveforms.is_empty(),
                "OP must not create false waveforms: {:?}",
                live_long_op.waveforms.iter().map(|w| &w.name).collect::<Vec<_>>()
            );
            assert_eq!(live_long_op.op_values.len(), 4, "op_values={:?}", live_long_op.op_values);
            assert!(live_long_op.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v(/Amplifier/IN)") && (*v - 6.0).abs() < 1e-4));
            assert!(live_long_op.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v(/Amplifier/OUT_LEFT)") && (*v - 4.0).abs() < 1e-4));
            assert!(live_long_op.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v(/Amplifier/OUT_RIGHT)") && (*v - 2.0).abs() < 1e-4));
            assert!(live_long_op.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("v1#branch") && (*v + 2.0e-3).abs() < 1e-6));

            // Live ngspice #5: long source name truncated to `v12345678#branc` in first OP column
            // must NOT create a spurious waveform and must merge with `v12345678#branch`.
            let long_src_op = "\
Long Source OP
V12345678 b 0 DC 2
R1 b a 1k
R2 a 0 1k
.op
.print op i(V12345678) v(a)
.end
";
            let live_long_src = run_ngspice(long_src_op).expect("live ngspice long source op");
            assert!(live_long_src.waveforms.is_empty(), "unexpected waveforms: {:?}", live_long_src.waveforms);
            let br_entries: Vec<_> = live_long_src
                .op_values
                .iter()
                .filter(|(k, _)| k.to_ascii_lowercase().contains("12345678"))
                .collect();
            assert_eq!(br_entries.len(), 1, "expected single normalized branch entry, got {br_entries:?}");
            assert!(br_entries[0].0.eq_ignore_ascii_case("v12345678#branch"));

            // Live ngspice #6: inline `;`, `$ `, and `//` comments on `.print` lines must be
            // stripped so subsequent `.print` lines keep exact labels.
            let comment_deck = "\
Inline Comments
V1 /Amplifier/OUT_1 0 DC 1
V2 /Amplifier/OUT_2 0 DC 2
V3 /Amplifier/OUT_3 0 DC 3
V4 /Amplifier/OUT_4 0 DC 4
.tran 1u 10u
.print tran v(/Amplifier/OUT_1) ; inline semicolon comment
.print tran v(/Amplifier/OUT_2) v(/Amplifier/OUT_3) v(/Amplifier/OUT_4) // inline slash comment
.end
";
            let live_comment = run_ngspice(comment_deck).expect("live ngspice inline comments");
            assert_eq!(live_comment.waveforms.len(), 4);
            for i in 0..4 {
                assert_eq!(live_comment.waveforms[i].name, format!("v(/Amplifier/OUT_{})", i + 1));
                assert!((live_comment.waveforms[i].y[0] - (i + 1) as f64).abs() < 1e-4);
            }

            // Live ngspice #7: stale/missing net in first `.print` line causes ngspice to drop
            // that line; surviving second `.print` line must keep its real name (OUT_RIGHT, 2 V)
            // and never be mislabeled as OUT_LEFT.
            let stale_deck = "\
Stale Print Line
V1 /Amplifier/IN 0 DC 6
R1 /Amplifier/IN /Amplifier/OUT_LEFT 1k
R2 /Amplifier/OUT_LEFT /Amplifier/OUT_RIGHT 1k
R3 /Amplifier/OUT_RIGHT 0 1k
.tran 1u 10u
.print tran v(/Amplifier/OUT_LEFT) v(/Amplifier/OUT_OLD)
.print tran v(/Amplifier/OUT_RIGHT)
.end
";
            let live_stale = run_ngspice(stale_deck).expect("live ngspice stale print line");
            assert_eq!(live_stale.waveforms.len(), 1);
            assert_eq!(live_stale.waveforms[0].name, "v(/Amplifier/OUT_RIGHT)");
            assert!((live_stale.waveforms[0].y[0] - 2.0).abs() < 1e-4);

            // Live ngspice #8: syntax error `v(a, b)` drops first `.print` line; surviving
            // second line keeps its real name.
            let pperror_deck = "\
PPerror Print Line
V1 /Amplifier/IN 0 DC 6
R1 /Amplifier/IN /Amplifier/OUT_LEFT 1k
R2 /Amplifier/OUT_LEFT /Amplifier/OUT_RIGHT 1k
R3 /Amplifier/OUT_RIGHT 0 1k
.tran 1u 10u
.print tran v(/Amplifier/OUT_LEFT, 0) v(/Amplifier/IN)
.print tran v(/Amplifier/OUT_RIGHT)
.end
";
            let live_pperr = run_ngspice(pperror_deck).expect("live ngspice pperror print line");
            assert_eq!(live_pperr.waveforms.len(), 1);
            assert_eq!(live_pperr.waveforms[0].name, "v(/Amplifier/OUT_RIGHT)");
            assert!((live_pperr.waveforms[0].y[0] - 2.0).abs() < 1e-4);

            // Live ngspice #9: whitespace-preceded `$comment` (without space after `$`) on
            // `.print op` (native ngspice mode, since PSpice/LTspice `ltpsa` does not treat `$`
            // as an inline comment) must be stripped so OUT_1..3 keep their exact voltages.
            let dollar_op_deck = "\
Dollar Comment OP
V1 /Amplifier/OUT_1 0 DC 1
V2 /Amplifier/OUT_2 0 DC 2
V3 /Amplifier/OUT_3 0 DC 3
.op
.print op v(/Amplifier/OUT_1) $comment
.print op v(/Amplifier/OUT_2) v(/Amplifier/OUT_3)
.end
";
            let live_dollar_op = run_ngspice_cancellable_with_compat(
                dollar_op_deck,
                None,
                NgspiceCompatMode::Ngspice,
                None,
            )
            .result
            .expect("live ngspice $comment op");
            assert!(live_dollar_op.waveforms.is_empty());
            assert!(!live_dollar_op.op_values.iter().any(|(k, _)| k.eq_ignore_ascii_case("v(/amplifier/ou")));
            for (n, expected) in [("v(/Amplifier/OUT_1)", 1.0), ("v(/Amplifier/OUT_2)", 2.0), ("v(/Amplifier/OUT_3)", 3.0)] {
                let got = live_dollar_op.op_values.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| *v);
                assert!(got.is_some_and(|v| (v - expected).abs() < 1e-4), "expected {n}={expected}, got {got:?} in {:?}", live_dollar_op.op_values);
            }

            // Live ngspice #10: `$comment` (no space after `$`) on `.print tran` keeps exact labels.
            let dollar_tran_deck = "\
Dollar Comment Tran
V1 /Amplifier/OUT_1 0 DC 1
V2 /Amplifier/OUT_2 0 DC 2
V3 /Amplifier/OUT_3 0 DC 3
.tran 1u 10u
.print tran v(/Amplifier/OUT_1) $comment
.print tran v(/Amplifier/OUT_2) v(/Amplifier/OUT_3)
.end
";
            let live_dollar_tran = run_ngspice_cancellable_with_compat(
                dollar_tran_deck,
                None,
                NgspiceCompatMode::Ngspice,
                None,
            )
            .result
            .expect("live ngspice $comment tran");
            assert_eq!(live_dollar_tran.waveforms.len(), 3);
            assert_eq!(live_dollar_tran.waveforms[0].name, "v(/Amplifier/OUT_1)");
            assert_eq!(live_dollar_tran.waveforms[1].name, "v(/Amplifier/OUT_2)");
            assert_eq!(live_dollar_tran.waveforms[2].name, "v(/Amplifier/OUT_3)");
        }

        // OP probe-count safeguard: when emitted OP columns != `specs.op.len()`, never shift
        // truncated columns onto the wrong full node name — accurate summary values stay intact.
        let mismatch_deck = "\
.op
.print op v(/Amplifier/OUT_1) v(/Amplifier/OUT_X)
.print op v(/Amplifier/OUT_2) v(/Amplifier/OUT_3)
.end
";
        let mismatch_stdout = "\
Node   Voltage
----   -------
/amplifier/out_1   1.000000e+00
/amplifier/out_2   2.000000e+00
/amplifier/out_3   3.000000e+00

Index   v(/amplifier/ou
-----------------------
0       1.000000e+00

Index   v(/amplifier/ou v(/amplifier/ou
---------------------------------------
0       2.000000e+00    3.000000e+00
";
        let mismatch_res = parse_ngspice_output_with_deck(mismatch_stdout, Some(mismatch_deck));
        for (n, expected) in [("v(/amplifier/out_1)", 1.0), ("v(/amplifier/out_2)", 2.0), ("v(/amplifier/out_3)", 3.0)] {
            let got = mismatch_res.op_values.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| *v);
            assert!(got.is_some_and(|v| (v - expected).abs() < 1e-6), "summary {n} corrupted: {got:?} in {:?}", mismatch_res.op_values);
        }

        // Empty-run / missing-sweep warning tests.
        let empty_res = SpiceRunResult {
            waveforms: Vec::new(),
            op_values: Vec::new(),
            raw_log: String::new(),
        };
        let w_empty = empty_run_warning(
            ".op\n.end\n",
            &empty_res,
            "Note: No compatibility mode selected!\nError: vector nope is not available or has zero length.\n",
        )
        .expect("empty run must warn");
        assert!(w_empty.contains("ngspice ran but returned nothing to plot"));
        assert!(w_empty.contains("nope"));
        assert!(w_empty.contains("Open the console for the full log."));

        if find_ngspice().is_ok() {
            // Live ngspice #11: `.tran` with `.print tran v(nope)` + `.meas` exits 0, keeps
            // `vat = 5`, and produces a visible warning naming `nope`.
            let meas_missing_deck = "\
Meas Missing Vector
V1 a 0 5
R1 a 0 1k
.tran 1u 10u
.print tran v(nope)
.meas tran vat FIND v(a) AT=5u
.end
";
            let out_meas = run_ngspice_cancellable(meas_missing_deck, None, None);
            let res_meas = out_meas.result.as_ref().expect("exit 0 with .meas");
            assert!(res_meas.waveforms.is_empty());
            assert!(
                res_meas.op_values.iter().any(|(k, v)| k.eq_ignore_ascii_case("vat") && (*v - 5.0).abs() < 1e-4),
                "expected vat=5 kept in op_values: {:?}",
                res_meas.op_values
            );
            let warn_meas = out_meas.warning.as_deref().expect("missing sweep trace must warn");
            assert!(warn_meas.contains("ngspice ran but returned nothing to plot"), "got {warn_meas}");
            assert!(warn_meas.contains("nope"), "expected nope in warning: {warn_meas}");
            assert!(warn_meas.contains("Open the console for the full log."), "got {warn_meas}");

            // Live ngspice #12: `.op` + `.tran` where `.op` populates `op_values` but `.tran`
            // produces zero traces warns while preserving OP values.
            let op_plus_empty_tran = "\
OP Plus Empty Tran
V1 /Amplifier/OUT_1 0 DC 1
VDD vdd 0 5
R1 vdd n1 1k
R2 n1 0 1k
.op
.tran 1u 10u
.print op v(n1) i(VDD)
.print tran v(n1) v(/Amplifier/OUT_1) i(V1)
.end
";
            let out_mixed = run_ngspice_cancellable(op_plus_empty_tran, None, None);
            let res_mixed = out_mixed.result.as_ref().expect("exit 0 with .op + .tran");
            assert!(res_mixed.waveforms.is_empty());
            assert!(!res_mixed.op_values.is_empty(), "expected .op values preserved");
            let warn_mixed = out_mixed.warning.as_deref().expect("empty requested sweep must warn");
            assert!(warn_mixed.contains("ngspice ran but returned nothing to plot"), "got {warn_mixed}");
            assert!(warn_mixed.contains("n1"), "expected n1 in warning: {warn_mixed}");

            // Live ngspice #13: normal `.tran` and `.op`-only with values produce NO warning.
            let normal_tran = "\
Normal Tran
V1 a 0 5
R1 a 0 1k
.tran 1u 10u
.print tran v(a)
.end
";
            let out_ok_tran = run_ngspice_cancellable(normal_tran, None, None);
            assert!(out_ok_tran.result.is_ok());
            assert!(out_ok_tran.warning.is_none(), "normal tran must not warn: {:?}", out_ok_tran.warning);

            let normal_op = "\
Normal OP
V1 a 0 5
R1 a 0 1k
.op
.print op v(a)
.end
";
            let out_ok_op = run_ngspice_cancellable(normal_op, None, None);
            assert!(out_ok_op.result.is_ok());
            assert!(out_ok_op.warning.is_none(), "normal op must not warn: {:?}", out_ok_op.warning);

            // State lifecycle: `set_run_outcome` surfaces warning and `switch_root` clears it.
            let mut st = SpiceSimState::default();
            st.set_run_outcome(out_meas);
            assert!(st.warning.is_some());
            st.switch_root(Some(PathBuf::from("/tmp/other.kicad_sch")));
            assert!(st.warning.is_none());

            // Live ngspice #14: partly dropped run (good `.print tran` + dropped `.print tran`
            // with missing vector) returns BOTH the surviving trace AND a visible warning.
            let partial_drop_deck = "\
Partial Drop
V1 a 0 5
R1 a 0 1k
.tran 1u 10u
.print tran v(a)
.print tran v(nope)
.end
";
            let out_partial = run_ngspice_cancellable(partial_drop_deck, None, None);
            let res_partial = out_partial.result.as_ref().expect("exit 0 on partial drop");
            assert_eq!(res_partial.waveforms.len(), 1);
            assert_eq!(res_partial.waveforms[0].name, "v(a)");
            let warn_partial = out_partial.warning.as_deref().expect("partial drop must warn");
            assert!(warn_partial.contains("Some requested signals are missing"), "got {warn_partial}");
            assert!(warn_partial.contains("nope"), "expected nope in warning: {warn_partial}");

            // Live ngspice #15: mixed `.tran` + `.ac` where transient misses `nope` and AC
            // succeeds — retains frequency trace and prefers `nope` over earlier `Warning: ... 'a'`.
            let mixed_tran_miss = "\
Mixed Tran Miss
V1 a 0 DC 5 AC 1
R1 a 0 1k
.save all
.tran 1u 10u
.ac dec 2 1 100
.print tran v(nope)
.print ac v(a)
.end
";
            let out_mt = run_ngspice_cancellable(mixed_tran_miss, None, None);
            let res_mt = out_mt.result.as_ref().expect("exit 0 on mixed tran miss");
            assert_eq!(res_mt.waveforms.len(), 1);
            assert_eq!(res_mt.waveforms[0].x_label.to_ascii_lowercase(), "frequency");
            let warn_mt = out_mt.warning.as_deref().expect("missing tran sweep must warn");
            assert!(warn_mt.contains("transient"), "expected missing sweep name: {warn_mt}");
            assert!(warn_mt.contains("nope"), "expected checkvalid nope over warning 'a': {warn_mt}");

            // Live ngspice #16: swapped mixed `.tran` + `.ac` where AC misses `nope` and tran
            // succeeds — retains time trace and names AC + `nope`.
            let mixed_ac_miss = "\
Mixed AC Miss
V1 a 0 DC 5 AC 1
R1 a 0 1k
.save all
.tran 1u 10u
.ac dec 2 1 100
.print tran v(a)
.print ac v(nope)
.end
";
            let out_ma = run_ngspice_cancellable(mixed_ac_miss, None, None);
            let res_ma = out_ma.result.as_ref().expect("exit 0 on mixed ac miss");
            assert_eq!(res_ma.waveforms.len(), 1);
            assert_eq!(res_ma.waveforms[0].x_label.to_ascii_lowercase(), "time");
            let warn_ma = out_ma.warning.as_deref().expect("missing ac sweep must warn");
            assert!(warn_ma.contains("AC"), "expected missing AC sweep name: {warn_ma}");
            assert!(warn_ma.contains("nope"), "expected nope in warning: {warn_ma}");

            // Live ngspice #17: `PPerror` dropped line + surviving line warns and includes the
            // offending line text from stderr.
            let pperr_partial = "\
PPerror Partial
V1 a 0 5
R1 a 0 1k
.tran 1u 10u
.print tran v(a, 0)
.print tran v(a)
.end
";
            let out_pp = run_ngspice_cancellable(pperr_partial, None, None);
            let res_pp = out_pp.result.as_ref().expect("exit 0 on pperror partial");
            assert_eq!(res_pp.waveforms.len(), 1);
            let warn_pp = out_pp.warning.as_deref().expect("pperror partial must warn");
            assert!(warn_pp.contains("Some requested signals are missing"), "got {warn_pp}");
            assert!(warn_pp.to_ascii_lowercase().contains("pperror"), "expected PPerror in {warn_pp}");
        }

        // Clean run whose stderr has only `Note:` lines produces NO warning.
        let ok_res = SpiceRunResult {
            waveforms: vec![SpiceWaveform {
                name: "v(a)".into(),
                x_label: "time".into(),
                x: vec![0.0, 1e-6],
                y: vec![5.0, 5.0],
                phase_deg: Vec::new(),
                color: 0xffffff,
                visible: true,
            }],
            op_values: Vec::new(),
            raw_log: String::new(),
        };
        assert!(empty_run_warning(
            ".tran 1u 10u\n.print tran v(a)\n.end\n",
            &ok_res,
            "Note: No compatibility mode selected!\nNote: something else\n"
        )
        .is_none());

        // Simulator clipboard PNG + exportPlotToSchematic S-expr + toggleSimSidePanel tests.
        let mut st_export = SpiceSimState::default();
        st_export.result = Some(ok_res);
        let png_bytes = st_export
            .render_plot_png_bytes()
            .expect("render_plot_png_bytes on valid waveform");
        assert!(png_bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]));
        let img_sexpr = spice_plot_to_schematic_image_sexpr(&png_bytes);
        assert!(img_sexpr.starts_with("(image (at 0 0)\n"));
        assert!(img_sexpr.contains("(uuid \""));
        assert!(img_sexpr.contains("(data\n"));
        // Verify our schematic clipboard parser accepts the generated `(image ...)` S-expr.
        let parsed_img = crate::editors::sexpr::parse(&img_sexpr).expect("valid image sexpr");
        assert_eq!(parsed_img.key(), "image");
        let data_node = parsed_img.get("data").expect("data node");
        let mut joined = String::new();
        for tok in data_node.items().iter().skip(1) {
            let s = tok.text();
            assert!(s.len() <= 76, "base64 chunk exceeds 76 chars: {}", s.len());
            joined.push_str(&s);
        }
        use base64::Engine;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(joined)
            .expect("valid base64");
        assert_eq!(decoded, png_bytes);
        assert!(
            crate::engine::glimpse(&img_sexpr, false).is_ok(),
            "schematic clipboard glimpse must accept exported plot image"
        );
        // Side panel defaults to true, toggles cleanly, and auto-reveals when enabling tuner/probes.
        assert!(!st_export.toggle_side_panel());
        assert!(st_export.toggle_side_panel());
        st_export.set_side_panel(false);
        assert!(st_export.toggle_tuner());
        assert!(st_export.ui.borrow().show_side_panel);
        st_export.set_side_panel(false);
        assert!(st_export.toggle_probes());
        assert!(st_export.ui.borrow().show_side_panel);
        st_export.set_side_panel(false);
        st_export.set_tuner(true);
        assert!(st_export.ui.borrow().show_side_panel);
        st_export.set_side_panel(false);
        st_export.set_probes(true);
        assert!(st_export.ui.borrow().show_side_panel);
        // One-click reopen when child is already enabled but Side Panel was hidden.
        st_export.set_side_panel(false);
        assert!(st_export.toggle_tuner(), "first toggle while side panel hidden must reopen");
        assert!(st_export.ui.borrow().show_side_panel);
        assert!(!st_export.toggle_tuner(), "second toggle while visible must hide tuner");
        st_export.set_probes(true);
        st_export.set_side_panel(false);
        assert!(st_export.toggle_probes(), "first toggle while side panel hidden must reopen probes");
        assert!(st_export.ui.borrow().show_side_panel);

        // Zoom history stack: zoom_in_x -> zoom_in_x -> undo_zoom -> redo_zoom -> new zoom clears redo.
        assert!(!st_export.undo_zoom());
        assert!(!st_export.redo_zoom());
        assert!(!st_export.zoom_out_x(), "already at full [0, 1] fit");
        assert!(st_export.zoom_in_x());
        let (x0_a, x1_a) = (st_export.ui.borrow().view_x0, st_export.ui.borrow().view_x1);
        assert!((x0_a - 0.25).abs() < 1e-9 && (x1_a - 0.75).abs() < 1e-9);
        assert!(st_export.zoom_in_x());
        assert!(st_export.undo_zoom());
        assert!((st_export.ui.borrow().view_x0 - x0_a).abs() < 1e-9);
        assert!(st_export.redo_zoom());
        assert!((st_export.ui.borrow().view_x0 - 0.375).abs() < 1e-9);
        assert!(st_export.undo_zoom());
        assert!(st_export.zoom_out_x(), "new zoom clears redo stack");
        assert!(!st_export.redo_zoom());
        // `switch_root` resets zoom and clears history.
        assert!(st_export.zoom_in_x());
        st_export.switch_root(Some(PathBuf::from("/tmp/zoom_other.kicad_sch")));
        assert!(!st_export.undo_zoom());
        assert!((st_export.ui.borrow().view_x0 - 0.0).abs() < 1e-9);
        assert!((st_export.ui.borrow().view_x1 - 1.0).abs() < 1e-9);

        // Trackpad proportional scroll zoom + 300 ms undo coalescing: 24 × 1 px events give the
        // same window as one 24 px wheel line and add only ONE undo step.
        let t0 = std::time::Instant::now();
        let mut wheel_ui = SpicePlotUi::default();
        assert!(wheel_ui.apply_scroll_zoom_x_at(0.5, 24.0, t0));
        let mut pad_ui = SpicePlotUi::default();
        for i in 0..24u64 {
            assert!(pad_ui.apply_scroll_zoom_x_at(0.5, 1.0, t0 + Duration::from_millis(i * 10)));
        }
        assert!((pad_ui.view_x0 - wheel_ui.view_x0).abs() < 1e-9);
        assert!((pad_ui.view_x1 - wheel_ui.view_x1).abs() < 1e-9);
        assert_eq!(pad_ui.zoom_undo_stack.len(), 1);
        assert!(pad_ui.undo_zoom());
        assert!((pad_ui.view_x0 - 0.0).abs() < 1e-9 && (pad_ui.view_x1 - 1.0).abs() < 1e-9);
        // A later scroll event > 300 ms after the previous one creates a second undo step.
        assert!(pad_ui.apply_scroll_zoom_x_at(0.5, 24.0, t0));
        assert!(pad_ui.apply_scroll_zoom_x_at(0.5, 24.0, t0 + Duration::from_millis(500)));
        assert_eq!(pad_ui.zoom_undo_stack.len(), 2);

        // Merged scroll gesture that returns to the prior undo top pops the duplicate entry.
        let mut ret_ui = SpicePlotUi::default();
        assert!(ret_ui.apply_zoom_x(0.25, 0.75));
        assert!(ret_ui.apply_scroll_zoom_x_at(0.5, 24.0, t0));
        assert!(ret_ui.apply_scroll_zoom_x_at(0.5, -24.0, t0 + Duration::from_millis(100)));
        assert_eq!(ret_ui.zoom_undo_stack.len(), 1);
        assert!(ret_ui.undo_zoom());
        assert!((ret_ui.view_x0 - 0.0).abs() < 1e-9 && (ret_ui.view_x1 - 1.0).abs() < 1e-9);

        // KiCad `.wbk` workbook JSON round-trip, custom directive load, file write, and refusal.
        let mut wbk_sim = SpiceSimState::default();
        wbk_sim.source_schematic = Some(PathBuf::from("/tmp/amp.kicad_sch"));
        wbk_sim.deck = "Amp\nV1 in 0 5\n.tran 1u 5m\n.end\n".into();
        wbk_sim.analysis = SpiceAnalysis::Transient;
        wbk_sim.ui.borrow_mut().custom_probes = vec!["V(in)".into(), "I(V1)".into()];
        wbk_sim.ui.borrow_mut().dotted_secondary = false;
        wbk_sim.ui.borrow_mut().show_legend = true;
        assert_eq!(
            wbk_sim.default_workbook_path().as_deref(),
            Some(Path::new("/tmp/amp.wbk"))
        );
        let wbk_json = wbk_sim.save_workbook_json();
        let mut loaded = SpiceSimState::default();
        loaded.deck = "Amp\nV1 in 0 5\n.op\n.end\n".into();
        let summary = loaded.load_workbook_json(&wbk_json).expect("load saved wbk");
        assert!(summary.contains("TRAN") && summary.contains("2 trace"));
        assert_eq!(loaded.analysis, SpiceAnalysis::Transient);
        assert!(loaded.deck.contains(".tran 1u 5m"));
        assert_eq!(loaded.custom_probes(), vec!["V(in)".to_string(), "I(V1)".to_string()]);
        assert!(!loaded.ui.borrow().dotted_secondary);
        assert!(loaded.ui.borrow().show_legend);
        assert!(loaded.load_workbook_json("{}").is_err());
        assert!(loaded.load_workbook_json("{\"tabs\": []}").is_err());

        let wbk_dir = tempfile::tempdir().unwrap();
        let wbk_out = write_spice_workbook(&wbk_dir.path().join("demo"), &wbk_json, None, false).unwrap();
        assert_eq!(wbk_out.extension().and_then(|e| e.to_str()), Some("wbk"));
        assert_eq!(std::fs::read_to_string(&wbk_out).unwrap(), wbk_json);
        // Unopened existing file must NOT be silently overwritten when `allow_overwrite == false`.
        assert!(write_spice_workbook(&wbk_out, &wbk_json, None, false).is_err());
        // Freshly emitted traces always carry nonzero `trace_type`.
        let parsed_fresh: serde_json::Value = serde_json::from_str(&wbk_json).unwrap();
        for tr in parsed_fresh["tabs"][0]["traces"].as_array().unwrap() {
            assert!(tr["trace_type"].as_u64().unwrap_or(0) > 0);
        }

        // Non-destructive patch: multi-tab KiCad v6 workbook with dual AC traces (517 & 521),
        // `.kicad adjustpaths`, measurements, and `user_defined_signals` keeps all extra data
        // while updating `tabs[0]` and never feeding `.kicad` options into the ngspice deck.
        let kicad_multi_wbk = r#"{
  "version": 6,
  "tabs": [
    {
      "analysis": "AC",
      "commands": [".tran 1n 2u", ".kicad adjustpaths", ".save all"],
      "traces": [
        { "trace_type": 517, "signal": "V(in)", "color": "rgb(255, 0, 0)", "view": 0 },
        { "trace_type": 521, "signal": "V(in)", "color": "rgb(255, 0, 0)", "view": 0 }
      ],
      "measurements": [{ "expr": "v_peak", "format": "V" }],
      "dottedSecondary": true,
      "legend": { "x": 12.0, "y": 34.0 }
    },
    {
      "analysis": "AC",
      "commands": [".ac dec 10 1 1Meg"],
      "traces": []
    }
  ],
  "user_defined_signals": ["V(in)*2"]
}"#;
        let mut patched_sim = SpiceSimState::default();
        patched_sim.deck = "Amp\nV1 in 0 5\nR1 in 0 1k\n.op\n.print tran v(in)\n.end\n".into();
        patched_sim.load_workbook_json(kicad_multi_wbk).expect("load multi-tab wbk");
        // Commands-first precedence: `.tran 1n 2u` wins over `"analysis": "AC"`.
        assert_eq!(patched_sim.analysis, SpiceAnalysis::Transient);
        assert!(patched_sim.deck.contains(".tran 1n 2u"));
        assert!(!patched_sim.deck.contains(".kicad adjustpaths"));
        assert_eq!(patched_sim.custom_probes(), vec!["V(in)".to_string()]);
        let saved_multi = patched_sim.save_workbook_json();
        let saved_val: serde_json::Value = serde_json::from_str(&saved_multi).unwrap();
        assert_eq!(saved_val["tabs"].as_array().unwrap().len(), 2);
        assert_eq!(saved_val["user_defined_signals"], serde_json::json!(["V(in)*2"]));
        assert_eq!(saved_val["tabs"][0]["traces"].as_array().unwrap().len(), 2);
        assert_eq!(saved_val["tabs"][0]["traces"][0]["trace_type"], 517);
        assert_eq!(saved_val["tabs"][0]["traces"][1]["trace_type"], 521);
        assert_eq!(saved_val["tabs"][0]["measurements"][0]["expr"], "v_peak");
        assert!(saved_val["tabs"][0]["commands"].as_array().unwrap().iter().any(|v| v == ".kicad adjustpaths"));

        // Regression #3: `.options` before `.op` must never be mistaken for `.op`.
        let mut op_sim = SpiceSimState::default();
        op_sim.analysis = SpiceAnalysis::OperatingPoint;
        op_sim.deck = "OpTest\nV1 in 0 5\nR1 in 0 1k\n.options reltol=1e-4\n.op\n.end\n".into();
        let op_saved: serde_json::Value = serde_json::from_str(&op_sim.save_workbook_json()).unwrap();
        assert_eq!(op_saved["tabs"][0]["commands"], serde_json::json!([".op"]));

        // Regression #4: multi-line command (`.tran ...\n.option ...`) and
        // trailing newline are preserved verbatim on Open -> Save (empty deck, loaded deck, and
        // after Run) and all lines are emitted into the run deck via `prepare_run_deck`.
        let multiline_wbk = r#"{
  "version": 8,
  "tabs": [
    {
      "analysis": "TRAN",
      "commands": [".tran 200n 2u\n.option reltol=0.01 method=gear", ".kicad adjustpaths"],
      "traces": [
        { "trace_type": 257, "signal": "V(in)", "color": "rgb(255, 0, 0)" },
        { "trace_type": 258, "signal": "P(R1)", "color": "rgb(0, 255, 0)" }
      ],
      "dottedSecondary": true,
      "legend": { "x": 1.0, "y": 2.0 }
    }
  ]
}"#;
        let orig_ml_val: serde_json::Value = serde_json::from_str(multiline_wbk).unwrap();
        let mut ml_sim = SpiceSimState::default();
        ml_sim.load_workbook_json(multiline_wbk).expect("load multiline wbk");
        let saved_ml_empty: serde_json::Value =
            serde_json::from_str(&ml_sim.save_workbook_json()).unwrap();
        assert_eq!(saved_ml_empty, orig_ml_val, "Open -> Save on empty deck must be lossless");
        let raw_div = "Div\nV1 in 0 5\nR1 in 0 1k\n.end\n";
        let (run_mode, run_base_deck) = prepare_run_deck(
            raw_div,
            ml_sim.analysis_overridden.then_some(ml_sim.analysis),
            ml_sim.analysis,
            ml_sim.workbook_directive.as_deref(),
            &ml_sim.workbook_extra_directives,
        );
        assert_eq!(run_mode, SpiceAnalysis::Transient);
        assert!(run_base_deck.contains(".tran 200n 2u\n"));
        assert!(run_base_deck.contains(".option reltol=0.01 method=gear\n"));
        ml_sim.deck = run_base_deck;
        let saved_ml_loaded: serde_json::Value =
            serde_json::from_str(&ml_sim.save_workbook_json()).unwrap();
        assert_eq!(saved_ml_loaded, orig_ml_val, "Open -> Save with loaded deck must be lossless");

        // Regression #6: switching analysis (TRAN -> AC and
        // AC -> TRAN) recomputes `trace_type` flags with cursor radio-button semantics (cursor1
        // only on gain when expanding TRAN -> AC; merging distinct cursor1 on phase 517 +
        // cursor2 on gain 521 while preferring gain color/view when collapsing AC -> TRAN).
        let tran_wbk = r#"{
  "version": 8,
  "tabs": [
    {
      "analysis": "TRAN",
      "commands": [".tran 1n 2u"],
      "traces": [
        {
          "trace_type": 257,
          "signal": "V(out)",
          "color": "rgb(11, 22, 33)",
          "view": 0,
          "cursor1": { "position": 1e-6, "window": { "id": 0 } }
        }
      ],
      "dottedSecondary": true
    }
  ]
}"#;
        let mut switch_sim = SpiceSimState::default();
        switch_sim.load_workbook_json(tran_wbk).unwrap();
        // Regression #7: same-mode click and TRAN -> AC -> TRAN round-trip
        // both keep the workbook's original `.tran 1n 2u` command.
        switch_sim.set_analysis(SpiceAnalysis::Transient);
        let same_mode_saved: serde_json::Value =
            serde_json::from_str(&switch_sim.save_workbook_json()).unwrap();
        assert_eq!(same_mode_saved["tabs"][0]["commands"], serde_json::json!([".tran 1n 2u"]));

        switch_sim.set_analysis(SpiceAnalysis::AcSweep);
        let ac_saved: serde_json::Value =
            serde_json::from_str(&switch_sim.save_workbook_json()).unwrap();
        let ac_traces = ac_saved["tabs"][0]["traces"].as_array().unwrap();
        assert_eq!(ac_traces.len(), 2, "TRAN -> AC should expand to gain + phase traces");
        assert_eq!(ac_traces[0]["signal"], "V(out)");
        assert_eq!(ac_traces[0]["trace_type"], 0x0001 | 0x0008 | 0x0400);
        assert_eq!(ac_traces[0]["color"], "rgb(11, 22, 33)");
        assert_eq!(ac_traces[0]["view"], 0);
        assert!(ac_traces[0].get("cursor1").is_some(), "gain trace should carry cursor1");
        assert_eq!(ac_traces[1]["signal"], "V(out)");
        assert_eq!(ac_traces[1]["trace_type"], 0x0001 | 0x0004 | 0x0400);
        assert_eq!(ac_traces[1]["color"], "rgb(11, 22, 33)");
        assert!(ac_traces[1].get("cursor1").is_none(), "phase trace must not duplicate cursor1");

        // Returning AC -> TRAN restores the opened `.tran 1n 2u` directive.
        switch_sim.set_analysis(SpiceAnalysis::Transient);
        let rt_saved: serde_json::Value =
            serde_json::from_str(&switch_sim.save_workbook_json()).unwrap();
        assert_eq!(rt_saved["tabs"][0]["commands"], serde_json::json!([".tran 1n 2u"]));

        // Reverse: AC with phase (517, cursor1) BEFORE gain (521, cursor2) -> TRAN collapses
        // pair to one 257 trace preferring gain's color/view and merging both cursor1 & cursor2.
        let ac_phase_first = r#"{
  "version": 8,
  "tabs": [
    {
      "analysis": "AC",
      "commands": [".ac dec 10 1 1Meg"],
      "traces": [
        { "trace_type": 517, "signal": "V(out)", "color": "rgb(1, 2, 3)", "view": 1, "cursor1": { "position": 100.0 } },
        { "trace_type": 521, "signal": "V(out)", "color": "rgb(11, 22, 33)", "view": 0, "cursor2": { "position": 1000.0 } }
      ],
      "dottedSecondary": true
    }
  ]
}"#;
        let mut rev_sim = SpiceSimState::default();
        rev_sim.load_workbook_json(ac_phase_first).unwrap();
        rev_sim.set_analysis(SpiceAnalysis::Transient);
        let tran_saved: serde_json::Value =
            serde_json::from_str(&rev_sim.save_workbook_json()).unwrap();
        let tran_traces = tran_saved["tabs"][0]["traces"].as_array().unwrap();
        assert_eq!(tran_traces.len(), 1, "AC -> TRAN should collapse gain + phase pair");
        assert_eq!(tran_traces[0]["signal"], "V(out)");
        assert_eq!(tran_traces[0]["trace_type"], 257);
        assert_eq!(tran_traces[0]["color"], "rgb(11, 22, 33)");
        assert_eq!(tran_traces[0]["view"], 0);
        assert!(tran_traces[0].get("cursor1").is_some(), "cursor1 from phase must survive");
        assert!(tran_traces[0].get("cursor2").is_some(), "cursor2 from gain must survive");

        // Regression #9: clicking the already-selected analysis sets
        // `analysis_overridden = true` while keeping any workbook directive; power/untyped traces
        // (`P(R15)` 272, `abs(v1:power)` 256) preserve their `tt & 0x0013` bits across TRAN -> AC -> Save -> TRAN.
        let mut click_sim = SpiceSimState::default();
        assert!(!click_sim.analysis_overridden);
        click_sim.set_analysis(SpiceAnalysis::Transient);
        assert!(click_sim.analysis_overridden);

        let power_wbk = r#"{
  "version": 8,
  "tabs": [
    {
      "analysis": "TRAN",
      "commands": [".tran 1n 2u"],
      "traces": [
        { "trace_type": 272, "signal": "P(R15)", "color": "rgb(200, 100, 0)" },
        { "trace_type": 256, "signal": "abs(v1:power)", "color": "rgb(0, 150, 200)" }
      ],
      "dottedSecondary": true
    }
  ]
}"#;
        let mut pwr_sim = SpiceSimState::default();
        pwr_sim.load_workbook_json(power_wbk).unwrap();
        pwr_sim.set_analysis(SpiceAnalysis::AcSweep);
        let pwr_ac_json = pwr_sim.save_workbook_json();
        let mut pwr_back = SpiceSimState::default();
        pwr_back.load_workbook_json(&pwr_ac_json).unwrap();
        pwr_back.set_analysis(SpiceAnalysis::Transient);
        let pwr_tran_val: serde_json::Value =
            serde_json::from_str(&pwr_back.save_workbook_json()).unwrap();
        let pwr_traces = pwr_tran_val["tabs"][0]["traces"].as_array().unwrap();
        assert_eq!(pwr_traces.len(), 2);
        assert_eq!(pwr_traces[0]["signal"], "P(R15)");
        assert_eq!(pwr_traces[0]["trace_type"], 272);
        assert_eq!(pwr_traces[1]["signal"], "abs(v1:power)");
        assert_eq!(pwr_traces[1]["trace_type"], 256);

        // Regression #11: clicking the highlighted analysis button or
        // round-tripping TRAN -> AC -> TRAN without a workbook preserves the schematic's own
        // `.tran 1n 2u` / `.ac dec 50 1k 2Meg` card, and non-ASCII probe names never panic.
        let sch_tran = "SchTran\nV1 in 0 5\nR1 in 0 1k\n.tran 1n 2u\n.end\n";
        let (_, keep_tran) = prepare_schematic_deck(sch_tran, Some(SpiceAnalysis::Transient), SpiceAnalysis::Transient);
        assert!(keep_tran.contains(".tran 1n 2u"), "same-mode override lost schematic .tran: {keep_tran}");
        let sch_ac = "SchAc\nV1 in 0 AC 1\nR1 in 0 1k\n.ac dec 50 1k 2Meg\n.end\n";
        let (_, keep_ac) = prepare_schematic_deck(sch_ac, Some(SpiceAnalysis::AcSweep), SpiceAnalysis::AcSweep);
        assert!(keep_ac.contains(".ac dec 50 1k 2Meg"), "same-mode override lost schematic .ac: {keep_ac}");
        let mut rt_sch = SpiceSimState::default();
        rt_sch.load_schematic_deck(PathBuf::from("/tmp/sch_tran.kicad_sch"), sch_tran.into());
        rt_sch.set_analysis(SpiceAnalysis::Transient);
        let (_, run_after_click) = prepare_run_deck(
            &rt_sch.raw_deck,
            rt_sch.analysis_overridden.then_some(rt_sch.analysis),
            rt_sch.analysis,
            rt_sch.workbook_directive.as_deref(),
            &rt_sch.workbook_extra_directives,
        );
        assert!(rt_sch.effective_deck().contains(".tran 1n 2u"));
        assert!(run_after_click.contains(".tran 1n 2u"), "preview and Run must both keep .tran 1n 2u");
        rt_sch.set_analysis(SpiceAnalysis::AcSweep);
        rt_sch.set_analysis(SpiceAnalysis::Transient);
        assert!(rt_sch.deck.contains(".tran 1n 2u"), "TRAN -> AC -> TRAN lost schematic .tran");

        // Regression #14: SPICE `+` continuation lines on an analysis directive
        // are included by `extract_active_analysis_command` and stripped when replaced by a
        // workbook directive so `.tran 1n 2u` never inherits a stale `+ 10u` TSTART.
        let cont_tran = "ContTran\nV1 in 0 5\nR1 in 0 1k\n.tran 1u 100u\n+ 10u\n.print tran v(in)\n.end\n";
        let mut cont_sim = SpiceSimState::default();
        cont_sim.load_schematic_deck(PathBuf::from("/tmp/cont.kicad_sch"), cont_tran.into());
        let cont_saved: serde_json::Value =
            serde_json::from_str(&cont_sim.save_workbook_json()).unwrap();
        assert_eq!(cont_saved["tabs"][0]["commands"], serde_json::json!([".tran 1u 100u\n+ 10u"]));
        let (_, replaced_cont) = prepare_run_deck(
            cont_tran,
            Some(SpiceAnalysis::Transient),
            SpiceAnalysis::Transient,
            Some(".tran 1n 2u"),
            &[],
        );
        assert!(replaced_cont.contains(".tran 1n 2u\n"));
        assert!(!replaced_cont.contains("+ 10u"), "stale + continuation leaked: {replaced_cont}");
        if find_ngspice().is_ok() {
            let cont_res = run_ngspice(&replaced_cont).expect("ngspice after stripping + 10u");
            let max_t = *cont_res.waveforms[0].x.last().unwrap();
            assert!((max_t - 2e-6).abs() < 1e-7, "expected ~2 us stop time, got {max_t}");
        }

        // Regression #15: switching analysis on a split `.tran 1u 100u\n+ 10u`
        // deck strips `+ 10u` so it never attaches to `R2 out 0 1k` (leaving V(out) == 0.5 at 1 kHz),
        // and multi-analysis schematics keep the clicked mode's own card (e.g. `.ac dec 50 1k 2Meg`).
        let split_div = "SplitDiv\nV1 in 0 AC 1\nR1 in out 1k\nR2 out 0 1k\n.tran 1u 100u\n+ 10u\n.end\n";
        let (_, split_ac) = prepare_run_deck(
            split_div,
            Some(SpiceAnalysis::AcSweep),
            SpiceAnalysis::AcSweep,
            None,
            &[],
        );
        assert!(
            !split_ac.lines().any(|l| l.trim_start().starts_with('+')),
            "stale + continuation leaked into AC deck: {split_ac}"
        );
        if find_ngspice().is_ok() {
            let ac_res = run_ngspice(&split_ac).expect("ngspice AC on split divider");
            let out_wf = ac_res.waveforms.iter().find(|w| w.name.eq_ignore_ascii_case("v(out)")).unwrap();
            let at_1k = out_wf
                .x
                .iter()
                .zip(out_wf.y.iter())
                .min_by(|(a, _), (b, _)| (*a - 1000.0).abs().total_cmp(&(*b - 1000.0).abs()))
                .map(|(_, y)| *y)
                .unwrap();
            assert!((at_1k - 0.5).abs() < 1e-3, "expected V(out)=0.5 at 1 kHz, got {at_1k}");
        }

        let dual_analysis = "Dual\nV1 in 0 AC 1\nR1 in out 1k\nR2 out 0 1k\n.tran 1n 2u\n.ac dec 50 1k 2Meg\n.end\n";
        let (_, dual_ac) = prepare_run_deck(
            dual_analysis,
            Some(SpiceAnalysis::AcSweep),
            SpiceAnalysis::AcSweep,
            None,
            &[],
        );
        assert!(dual_ac.contains(".ac dec 50 1k 2Meg"), "clicked AC lost schematic's .ac card: {dual_ac}");
        assert!(!dual_ac.contains(".tran 1n 2u"), "clicked AC should drop .tran card: {dual_ac}");

        // Regression #17: whenever a
        // schematic declares multiple distinct top-level analyses, both explicit overrides AND
        // unforced (`None`) runs select a single analysis via `apply_analysis_to_deck` (preserving
        // matching custom `.print` cards and keeping `raw_deck` intact for later mode switches).
        let asym_deck = "Asym\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.tran 1u 100u\n.ac lin 3 1k 2k\n.print ac v(out)\n.end\n";
        let (_, forced_tran) = prepare_run_deck(
            asym_deck,
            Some(SpiceAnalysis::Transient),
            SpiceAnalysis::Transient,
            None,
            &[],
        );
        assert!(forced_tran.contains(".tran 1u 100u"));
        assert!(!forced_tran.contains(".ac lin 3 1k 2k"), "explicit TRAN must drop .ac: {forced_tran}");
        assert!(!forced_tran.contains(".print ac"), "explicit TRAN must drop .print ac: {forced_tran}");
        assert!(forced_tran.contains(".print tran"), "explicit TRAN must emit .print tran: {forced_tran}");
        let (_, forced_ac) = prepare_run_deck(
            asym_deck,
            Some(SpiceAnalysis::AcSweep),
            SpiceAnalysis::AcSweep,
            None,
            &[],
        );
        assert!(forced_ac.contains(".ac lin 3 1k 2k"));
        assert!(forced_ac.contains(".print ac v(out)"), "explicit AC must preserve custom .print ac: {forced_ac}");
        assert!(!forced_ac.contains(".tran 1u 100u"));
        let (unforced_mode, unforced_multi) =
            prepare_run_deck(asym_deck, None, SpiceAnalysis::Transient, None, &[]);
        assert_eq!(unforced_mode, SpiceAnalysis::Transient);
        assert_eq!(
            unforced_multi, forced_tran,
            "unforced multi-analysis run must select the first analysis cleanly instead of failing ngspice"
        );
        // Test cases: AC-first (`.ac` then `.tran`) with `Some(AcSweep)`, and 4-way
        // `.op`/`.dc`/`.tran`/`.ac` with `Some(OperatingPoint)`.
        let ac_first = "AcFirst\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.ac dec 50 1k 2Meg\n.tran 1n 2u\n.end\n";
        let (_, ac_only) = prepare_run_deck(ac_first, Some(SpiceAnalysis::AcSweep), SpiceAnalysis::AcSweep, None, &[]);
        assert!(ac_only.contains(".ac dec 50 1k 2Meg"));
        assert!(!ac_only.contains(".tran 1n 2u"));
        let four_way = "Four\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.op\n.dc V1 0 3 0.5\n.tran 1n 2u\n.ac dec 50 1k 2Meg\n.end\n";
        let (_, op_only) = prepare_run_deck(four_way, Some(SpiceAnalysis::OperatingPoint), SpiceAnalysis::OperatingPoint, None, &[]);
        assert!(op_only.contains(".op\n"));
        assert!(!op_only.contains(".dc "));
        assert!(!op_only.contains(".tran "));
        assert!(!op_only.contains(".ac "));
        if find_ngspice().is_ok() {
            let tr_res = run_ngspice(&forced_tran).expect("explicit TRAN on multi-analysis deck");
            assert!(!tr_res.waveforms.is_empty());
            let ac_res = run_ngspice(&forced_ac).expect("explicit AC on multi-analysis deck");
            assert_eq!(ac_res.waveforms.len(), 1);
            assert_eq!(ac_res.waveforms[0].x.len(), 3);

            // Regression #18: split `.print\n+ tran v(in,out)` on a mixed deck
            // determines the mode from the joined logical card and retains the differential trace.
            let split_print = "SplitPrint\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.tran 1u 100u\n.ac lin 3 1k 2k\n.print\n+ tran v(in,out)\n.end\n";
            let (_, split_tran) = prepare_run_deck(
                split_print,
                Some(SpiceAnalysis::Transient),
                SpiceAnalysis::Transient,
                None,
                &[],
            );
            assert!(split_tran.contains(".print\n+ tran v(in,out)"), "split .print tran lost: {split_tran}");
            let sp_res = run_ngspice(&split_tran).expect("ngspice split .print tran");
            assert_eq!(sp_res.waveforms.len(), 1, "expected 1 differential v(in,out) trace");
            assert!((sp_res.waveforms[0].y[0] - 0.5).abs() < 1e-3);

            // Regression #19: mismatched `.meas tran`, leftover
            // `.noise`, and duplicate `.tran` cards are stripped cleanly so ngspice runs one
            // analysis cleanly without exiting 1.
            let meas_deck = "MeasMix\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.tran 1n 2u\n.ac dec 50 1k 2Meg\n.meas tran m max v(out)\n.end\n";
            let (_, meas_ac) = prepare_run_deck(meas_deck, Some(SpiceAnalysis::AcSweep), SpiceAnalysis::AcSweep, None, &[]);
            assert!(!meas_ac.contains(".meas tran"), "mismatched .meas tran leaked into AC: {meas_ac}");
            let meas_ac_res = run_ngspice(&meas_ac).expect("AC must run after dropping .meas tran");
            assert!(!meas_ac_res.waveforms.is_empty());

            let noise_deck = "NoiseMix\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.tran 1n 2u\n.noise v(out) V1 dec 10 1 1k\n.end\n";
            let (_, noise_tran) = prepare_run_deck(noise_deck, None, SpiceAnalysis::Transient, None, &[]);
            assert!(!noise_tran.contains(".noise"), ".noise must be dropped on TRAN run: {noise_tran}");
            let noise_res = run_ngspice(&noise_tran).expect("TRAN must run after dropping .noise");
            assert!(!noise_res.waveforms.is_empty());

            let dup_tran = "DupTran\nV1 in 0 1\nR1 in out 1k\nR2 out 0 1k\n.tran 1n 2u\n.tran 1n 4u\n.end\n";
            let (_, wbk_3u) = prepare_run_deck(dup_tran, Some(SpiceAnalysis::Transient), SpiceAnalysis::Transient, Some(".tran 1n 3u"), &[]);
            assert!(wbk_3u.contains(".tran 1n 3u"));
            assert!(!wbk_3u.contains(".tran 1n 4u"), "duplicate .tran 1n 4u leaked: {wbk_3u}");
            let dup_res = run_ngspice(&wbk_3u).expect("ngspice single .tran 1n 3u");
            let max_t = *dup_res.waveforms[0].x.last().unwrap();
            assert!((max_t - 3e-6).abs() < 1e-7, "expected ~3 us stop time, got {max_t}");

            // Regression #20: inline `;` or `//` comments on the first line of
            // a split `.print` or `.meas` card are stripped before token detection while
            // preserving the original physical lines.
            for cmt in ["; note", "// note"] {
                let cmt_print = format!(
                    "CmtPrint\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 2k\n.tran 1u 100u\n.ac lin 3 1k 2k\n.print {cmt}\n+ tran v(in,out)\n.end\n"
                );
                let (_, cmt_tran) = prepare_run_deck(
                    &cmt_print,
                    Some(SpiceAnalysis::Transient),
                    SpiceAnalysis::Transient,
                    None,
                    &[],
                );
                assert!(
                    cmt_tran.contains(&format!(".print {cmt}\n+ tran v(in,out)")),
                    "split .print with inline comment lost: {cmt_tran}"
                );
                let res = run_ngspice(&cmt_tran).expect("ngspice split .print with inline comment");
                assert_eq!(res.waveforms.len(), 1);
                assert!((res.waveforms[0].y[0] - (1.0 / 3.0)).abs() < 1e-3);

                let cmt_meas = format!(
                    "CmtMeas\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 2k\n.tran 1u 100u\n.ac lin 3 1k 2k\n.meas {cmt}\n+ tran m max v(out)\n.end\n"
                );
                let (_, cmt_ac) = prepare_run_deck(
                    &cmt_meas,
                    Some(SpiceAnalysis::AcSweep),
                    SpiceAnalysis::AcSweep,
                    None,
                    &[],
                );
                assert!(!cmt_ac.contains(".meas"), "split mismatched .meas with inline comment leaked: {cmt_ac}");
                let ac_ok = run_ngspice(&cmt_ac).expect("AC must run after dropping commented .meas tran");
                assert!(!ac_ok.waveforms.is_empty());
            }

            // Regression #21:
            // - Single-analysis deck with mismatched `.meas tran` + `.ac` (or `.meas dc` + `.tran`
            //   with workbook replacement) drops mismatched `.meas` cleanly.
            // - `.four` is kept only for Transient (dropped on AC/DC).
            // - `.noise`-only deck runs its spectrum and integrated plots instead of
            //   default `.tran`, while clicking TRAN runs transient cleanly.
            let single_mismatch = "SingleMeas\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.meas tran m max v(out)\n.ac dec 50 1k 2Meg\n.end\n";
            let (_, single_ac) = prepare_run_deck(single_mismatch, None, SpiceAnalysis::Transient, None, &[]);
            assert!(!single_ac.contains(".meas"), "mismatched .meas tran leaked on single-analysis AC: {single_ac}");
            let single_ac_res = run_ngspice(&single_ac).expect("single AC after dropping .meas tran");
            assert!(!single_ac_res.waveforms.is_empty());

            let four_deck = "FourDeck\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.tran 1n 2u\n.four 1Meg v(out)\n.end\n";
            let (_, four_ac) = prepare_run_deck(four_deck, Some(SpiceAnalysis::AcSweep), SpiceAnalysis::AcSweep, None, &[]);
            assert!(!four_ac.contains(".four"), ".four leaked into AC: {four_ac}");
            let four_ac_res = run_ngspice(&four_ac).expect("AC after dropping .four");
            assert!(!four_ac_res.waveforms.is_empty());
            let (_, four_tran) = prepare_run_deck(four_deck, Some(SpiceAnalysis::Transient), SpiceAnalysis::Transient, None, &[]);
            assert!(four_tran.contains(".four 1Meg v(out)"), ".four must be kept on TRAN: {four_tran}");

            let noise_only = "NoiseOnly\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.noise v(out) V1 dec 10 1 1k\n.end\n";
            let (_, noise_deck) = prepare_run_deck(noise_only, None, SpiceAnalysis::Transient, None, &[]);
            let noise = run_ngspice(&noise_deck).unwrap();
            assert!(noise.waveforms.iter().any(|w| w.name.ends_with("onoise_spectrum") && w.x.len() == 31));
            assert!(noise.op_values.iter().any(|(k, v)| k.ends_with("onoise_total") && *v > 0.0));
            for (card, plot) in [(".sens v(out) ac dec 3 1 1k", "sens1"), (".disto dec 3 1 1k", "disto2")] {
                let input = noise_only.replace(".noise v(out) V1 dec 10 1 1k", card)
                    .replace("AC 1", "AC 1 DISTOF1 1");
                let result = run_ngspice(&input).unwrap();
                assert!(result.waveforms.iter().any(|w| w.name.starts_with(plot) && w.x.len() == 10));
            }
            let (_, noise_forced_tran) = prepare_run_deck(noise_only, Some(SpiceAnalysis::Transient), SpiceAnalysis::Transient, None, &[]);
            let noise_tran_res = run_ngspice(&noise_forced_tran).expect("noise-only with TRAN click must run");
            assert!(!noise_tran_res.waveforms.is_empty());

            // Regression #22: user comment starting `* Unsupported analysis: `
            // in a valid multi-line deck must NOT trigger the single-line refusal check.
            let user_cmt_deck = "UserCmt\n* Unsupported analysis: user note\nV1 in 0 5\nR1 in 0 1k\n.tran 1u 2u\n.print tran v(in)\n.end\n";
            let user_cmt_res = run_ngspice(user_cmt_deck).expect("valid deck with user comment must run");
            assert_eq!(user_cmt_res.waveforms.len(), 1);
        }

        // Regression #23: vertical zoom (`zoomInVertically`/`zoomOutVertically`/`Fit`), mixed
        // X+Y zoom undo/redo, PNG Y-zoom export, and `toggleTrackCursor`.
        let vz = SpiceSimState::default();
        assert!(vz.zoom_in_y());
        assert!(vz.zoom_in_x());
        {
            let st = vz.ui.borrow();
            assert!((st.view_y0 - 0.125).abs() < 1e-9 && (st.view_y1 - 0.875).abs() < 1e-9);
            assert!((st.view_x0 - 0.25).abs() < 1e-9 && (st.view_x1 - 0.75).abs() < 1e-9);
        }
        assert!(vz.zoom_fit());
        {
            let st = vz.ui.borrow();
            assert!((st.view_y0 - 0.0).abs() < 1e-9 && (st.view_y1 - 1.0).abs() < 1e-9);
            assert!((st.view_x0 - 0.0).abs() < 1e-9 && (st.view_x1 - 1.0).abs() < 1e-9);
        }
        assert!(vz.undo_zoom());
        {
            let st = vz.ui.borrow();
            assert!((st.view_y0 - 0.125).abs() < 1e-9 && (st.view_x0 - 0.25).abs() < 1e-9);
        }
        assert!(vz.redo_zoom());
        assert!(vz.undo_zoom());
        assert!(vz.zoom_out_y());
        {
            let st = vz.ui.borrow();
            assert!((st.view_y0 - 0.0).abs() < 1e-9 && (st.view_y1 - 1.0).abs() < 1e-9);
        }
        assert!(vz.toggle_track_cursor());
        vz.ui.borrow_mut().hover_x_frac = Some(0.4);
        assert!(!vz.toggle_track_cursor());
        assert!(vz.ui.borrow().hover_x_frac.is_none());

        // Regression #25:
        // 1. Track Cursor must stay responsive at 40× centered wheel zoom (`0.49995..0.50005`,
        //    1000 px plot width) instead of freezing behind a 1e-4 full-fraction threshold, and
        //    must hide (`Some(None)`) when leaving the plot rather than clamping to either edge.
        let mut prev_hover: Option<f64> = None;
        let mut updates = 0usize;
        for px_i in 0..=1000 {
            if let Some(next) = track_cursor_hover_update(
                16.0 + px_i as f64,
                16.0,
                1000.0,
                0.49995,
                0.50005,
                prev_hover,
            ) {
                prev_hover = next;
                updates += 1;
            }
        }
        assert_eq!(updates, 1001, "1000 px sweep at 40x zoom must update on every 1 px step");
        assert!(prev_hover.is_some());
        assert_eq!(
            track_cursor_hover_update(15.0, 16.0, 1000.0, 0.49995, 0.50005, prev_hover),
            Some(None),
            "pointer left of plot must hide Track Cursor instead of clamping"
        );
        assert_eq!(
            track_cursor_hover_update(1017.0, 16.0, 1000.0, 0.49995, 0.50005, prev_hover),
            Some(None),
            "pointer right of plot must hide Track Cursor instead of clamping"
        );
        assert_eq!(
            track_cursor_hover_update(15.0, 16.0, 1000.0, 0.49995, 0.50005, None),
            None,
            "already hidden outside plot needs no repaint"
        );

        // 2. Shift+wheel pointer-anchored Y zoom keeps the 5 V rail visible at the top
        //    (`anchor_y = 1.0` -> `1.25..5.0 V`) and the 0 V rail visible at the bottom
        //    (`anchor_y = 0.0` -> `0.0..3.75 V`), handles X11/Windows horizontal Shift+wheel
        //    remapping (`Lines(1,0)` == `Pixels(0,24)`), and separates X vs Y undo bursts.
        assert!((scroll_zoom_delta(24.0, 0.0, true) - scroll_zoom_delta(0.0, 24.0, true)).abs() < 1e-9);
        assert!((scroll_zoom_delta(-24.0, 0.0, true) - (-24.0)).abs() < 1e-9);
        assert!((scroll_zoom_delta(24.0, 0.0, false) - 0.0).abs() < 1e-9);

        let sq_wf = SpiceWaveform {
            name: "v(sq)".into(),
            x_label: "time".into(),
            x: vec![0.0, 1e-3, 1e-3, 2e-3],
            y: vec![0.0, 0.0, 5.0, 5.0],
            phase_deg: Vec::new(),
            visible: true,
            color: 0x76e0c3,
        };
        let mut yz_ui = SpicePlotUi::default();
        let yt0 = std::time::Instant::now();
        assert!(yz_ui.apply_scroll_zoom_y_at(1.0, scroll_zoom_delta(24.0, 0.0, true), yt0));
        let top_frame = PlotFrame::compute_xy(
            &[sq_wf.clone()],
            yz_ui.view_x0,
            yz_ui.view_x1,
            yz_ui.view_y0,
            yz_ui.view_y1,
            0.0,
            0.0,
            100.0,
            100.0,
        )
        .unwrap();
        assert!((top_frame.min_y - 1.25).abs() < 1e-6 && (top_frame.max_y - 5.0).abs() < 1e-6);
        assert!((0.0..=100.0).contains(&top_frame.y_to_px(5.0)), "5 V rail must remain visible");
        assert!(yz_ui.apply_scroll_zoom_y_at(1.0, 24.0, yt0 + Duration::from_millis(100)));
        assert_eq!(yz_ui.zoom_undo_stack.len(), 1, "same-axis Shift+wheel burst coalesces");
        assert!(yz_ui.undo_zoom());
        assert!((yz_ui.view_y0 - 0.0).abs() < 1e-9 && (yz_ui.view_y1 - 1.0).abs() < 1e-9);

        // Bottom anchor (`anchor_y = 0.0`) keeps 0 V in view (`0.0..3.75 V`).
        assert!(yz_ui.apply_scroll_zoom_y_at(0.0, 24.0, yt0));
        let bot_frame = PlotFrame::compute_xy(
            &[sq_wf],
            yz_ui.view_x0,
            yz_ui.view_x1,
            yz_ui.view_y0,
            yz_ui.view_y1,
            0.0,
            0.0,
            100.0,
            100.0,
        )
        .unwrap();
        assert!((bot_frame.min_y - 0.0).abs() < 1e-6 && (bot_frame.max_y - 3.75).abs() < 1e-6);
        assert!((0.0..=100.0).contains(&bot_frame.y_to_px(0.0)), "0 V rail must remain visible");

        // Switching from X wheel to Shift+wheel Y within 300 ms creates two separate undo steps.
        let mut axis_ui = SpicePlotUi::default();
        assert!(axis_ui.apply_scroll_zoom_x_at(0.5, 24.0, yt0));
        assert!(axis_ui.apply_scroll_zoom_y_at(0.5, 24.0, yt0 + Duration::from_millis(50)));
        assert_eq!(axis_ui.zoom_undo_stack.len(), 2, "X->Y axis switch must not merge undo steps");
        assert!(axis_ui.undo_zoom());
        assert!((axis_ui.view_y0 - 0.0).abs() < 1e-9 && axis_ui.view_x0 > 0.0, "first undo reverts Y only");
        assert!(axis_ui.undo_zoom());
        assert!((axis_ui.view_x0 - 0.0).abs() < 1e-9, "second undo reverts X");

        // 3. Adaptive Bode decimal precision: high Y zoom
        //    (`0.49..0.51` and `0.49995..0.50005`) keeps dB and phase labels distinct.
        assert_eq!(fixed_decimals_for_step(90.0, 0, 6), 0);
        assert_eq!(fixed_decimals_for_step(1.8, 0, 6), 1);
        assert_eq!(fixed_decimals_for_step(0.28, 1, 6), 2);
        let bode_hi_wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![1.0, 100.0, 10000.0],
            y: vec![0.1, 0.0562341325, 0.0316227766], // -20 dB .. -30 dB
            phase_deg: vec![0.0, -45.0, -90.0],
            visible: true,
            color: 0x76e0c3,
        };
        let hi_sum = waveform_range_summary_xy(&[bode_hi_wf.clone()], true, 0.0, 1.0, 0.49995, 0.50005).unwrap();
        assert!(
            hi_sum.contains("-25.0005") && hi_sum.contains("-24.9995")
                && hi_sum.contains("-0.018°") && hi_sum.contains("+0.018°"),
            "high-zoom Bode summary must show distinct adaptive endpoints: {hi_sum}"
        );
        let mid_sum = waveform_range_summary_xy(&[bode_hi_wf], true, 0.0, 1.0, 0.49, 0.51).unwrap();
        assert!(
            mid_sum.contains("-3.6°") && mid_sum.contains("+3.6°"),
            "0.49..0.51 Bode phase summary must show 1 decimal: {mid_sum}"
        );

        // Regression #26 (`eeschema.Simulation.simAnalysisProperties` + Track Cursor units):
        // 1. Track Cursor readout shows s / V / A units on transient traces.
        let tran_unit_wfs = vec![
            SpiceWaveform {
                name: "v(in)".into(),
                x_label: "time".into(),
                x: vec![0.0, 1e-3],
                y: vec![-5.0, -5.0],
                phase_deg: Vec::new(),
                visible: true,
                color: 0x76e0c3,
            },
            SpiceWaveform {
                name: "i(V1)".into(),
                x_label: "time".into(),
                x: vec![0.0, 1e-3],
                y: vec![-2.5e-3, -2.5e-3],
                phase_deg: Vec::new(),
                visible: true,
                color: 0xff9494,
            },
        ];
        let tran_ro = compute_cursor_readout(&tran_unit_wfs, 0.75, 0.75).unwrap();
        let tran_line = format_track_cursor_readout(&tran_ro, false, f64::INFINITY);
        assert!(
            tran_line.contains("750.00us")
                && tran_line.contains("v(in): -5.000V")
                && tran_line.contains("i(V1): -2.50mA"),
            "transient Track Cursor readout must include s/V/A units: {tran_line}"
        );

        // 2. `parse_sim_analysis_command` validates .op / .tran / .ac / .dc + optional .option
        //    and rejects invalid/unsupported directives.
        assert_eq!(
            parse_sim_analysis_command(".op", ""),
            Ok((SpiceAnalysis::OperatingPoint, ".op".into()))
        );
        assert!(parse_sim_analysis_command(".op extra", "").is_err());
        assert_eq!(
            parse_sim_analysis_command(".tran 1n 5u 1u 10n UIC", "reltol=0.01 method=gear"),
            Ok((
                SpiceAnalysis::Transient,
                ".tran 1n 5u 1u 10n uic\n.option reltol=0.01 method=gear".into()
            ))
        );
        assert!(parse_sim_analysis_command(".tran 1n 5u 6u", "").is_err(), "tstart >= tstop");
        assert!(parse_sim_analysis_command(".tran 0 5u", "").is_err(), "tstep == 0");
        assert_eq!(
            parse_sim_analysis_command(".ac DEC 50 100 10Meg", ".options abstol=1e-10"),
            Ok((
                SpiceAnalysis::AcSweep,
                ".ac dec 50 100 10Meg\n.option abstol=1e-10".into()
            ))
        );
        assert!(parse_sim_analysis_command(".ac dec 50 10k 1k", "").is_err(), "fstop <= fstart");
        assert!(parse_sim_analysis_command(".ac log 50 1 1k", "").is_err(), "bad scale");
        assert_eq!(
            parse_sim_analysis_command(".dc V1 0 5 0.1", ""),
            Ok((SpiceAnalysis::DcSweep, ".dc V1 0 5 0.1".into()))
        );
        assert_eq!(
            parse_sim_analysis_command(".dc V1 5 0 -0.1", ""),
            Ok((SpiceAnalysis::DcSweep, ".dc V1 5 0 -0.1".into()))
        );
        assert!(parse_sim_analysis_command(".dc V1 0 5 -0.1", "").is_err(), "wrong step sign");
        assert_eq!(
            parse_sim_analysis_command(".dc V1 0 5 0.1 V2 5 0 -1", ""),
            Ok((SpiceAnalysis::DcSweep, ".dc V1 0 5 0.1 V2 5 0 -1".into()))
        );
        assert!(
            parse_sim_analysis_command(".dc V1 0 5 0.1 V1 5 0 -1", "").is_err(),
            "two-source DC sweep must reject identical sources"
        );
        assert!(parse_sim_analysis_command(".noise v(out) V1 dec 10 1 1k", "").is_ok());
        assert!(parse_sim_analysis_command(".tran 1n 2u", ".end").is_err(), "non-option rejected");

        // Regression #27:
        // 1. SPICE `{...}` / `'...'` expressions (including spaces inside quotes) are accepted.
        assert_eq!(
            parse_sim_analysis_command(".tran {ts} {tstop}", ""),
            Ok((SpiceAnalysis::Transient, ".tran {ts} {tstop}".into()))
        );
        assert_eq!(
            parse_sim_analysis_command(".tran 'ts' '2 * tstop'", ""),
            Ok((SpiceAnalysis::Transient, ".tran 'ts' '2 * tstop'".into()))
        );
        assert_eq!(
            parse_sim_analysis_command(".ac dec {pts} {f1} 'f1 * 100'", ""),
            Ok((SpiceAnalysis::AcSweep, ".ac dec {pts} {f1} 'f1 * 100'".into()))
        );
        assert!(parse_sim_analysis_command(".tran 'unclosed", "").is_err());
        // 2. `.ac` with `M` (milli) stop < start explains `M` vs `Meg`; single-point `.ac lin 1 1k 1k`,
        //    `Hz` unit suffixes (`1Hz`, `1MegHz`), and pasted inline comments (`; note`) are accepted.
        let m_err = parse_sim_analysis_command(".ac dec 10 1 100M", "").unwrap_err();
        assert!(m_err.contains("Meg"), "expected M=milli / Meg hint: {m_err}");
        assert_eq!(
            parse_sim_analysis_command(".ac lin 1 1k 1k", ""),
            Ok((SpiceAnalysis::AcSweep, ".ac lin 1 1k 1k".into()))
        );
        assert_eq!(
            parse_sim_analysis_command(".ac dec 10 1Hz 1MegHz", ""),
            Ok((SpiceAnalysis::AcSweep, ".ac dec 10 1Hz 1MegHz".into()))
        );
        assert_eq!(
            parse_sim_analysis_command(".tran 1u 200u ; note", ""),
            Ok((SpiceAnalysis::Transient, ".tran 1u 200u".into()))
        );
        // Single-point AC Bode PNG export succeeds and centers horizontally.
        let single_bode = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![1000.0],
            y: vec![0.5],
            phase_deg: vec![-45.0],
            visible: true,
            color: 0x76e0c3,
        };
        let single_frame = PlotFrame::compute_xy(&[single_bode.clone()], 0.0, 1.0, 0.0, 1.0, 10.0, 0.0, 100.0, 100.0).unwrap();
        assert!((single_frame.x_to_px(1000.0) - 60.0).abs() < 1e-6, "single-point X must center horizontally");
        let single_png = render_spice_plot_png_xy(&[single_bode], true, true, true, true, 0.0, 1.0, 0.0, 1.0, None, 400, 200)
            .expect("single-point AC PNG export");
        assert!(single_png.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Regression #28: picosecond / sub-ps spans (`.tran 10f 1p` and
        // `.tran 1p 1n` zoomed `[0, 0.0001]`) must map across the full plot width rather than
        // collapsing to the center line.
        let ps_wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "time".into(),
            x: vec![0.0, 0.5e-12, 1.0e-12],
            y: vec![0.0, 2.5, 5.0],
            phase_deg: Vec::new(),
            visible: true,
            color: 0x76e0c3,
        };
        let ps_frame = PlotFrame::compute_xy(&[ps_wf], 0.0, 1.0, 0.0, 1.0, 10.0, 0.0, 100.0, 100.0).unwrap();
        assert!((ps_frame.x_to_px(0.0) - 10.0).abs() < 1e-6);
        assert!((ps_frame.x_to_px(0.5e-12) - 60.0).abs() < 1e-6);
        assert!((ps_frame.x_to_px(1.0e-12) - 110.0).abs() < 1e-6);
        let ns_wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "time".into(),
            x: vec![0.0, 1.0e-9],
            y: vec![0.0, 5.0],
            phase_deg: Vec::new(),
            visible: true,
            color: 0x76e0c3,
        };
        let ns_zoom = PlotFrame::compute_xy(&[ns_wf], 0.0, 0.0001, 0.0, 1.0, 10.0, 0.0, 100.0, 100.0).unwrap();
        assert!((ns_zoom.x_to_px(0.0) - 10.0).abs() < 1e-6);
        assert!((ns_zoom.x_to_px(1.0e-13) - 110.0).abs() < 1e-6);

        // Regression #29:
        // 1. Bare `1A` must be refused (in SPICE `a` is atto = 1e-18) with an explicit hint, while
        //    `1mA` / `500uA` still parse as milli/micro.
        assert!(parse_spice_value("1A").is_none());
        assert!((parse_spice_value("1mA").unwrap() - 1e-3).abs() < 1e-12);
        let amp_err = parse_sim_analysis_command(".dc I1 0 1A 0.5A", "").unwrap_err();
        assert!(amp_err.contains("atto"), "expected atto hint for 1A: {amp_err}");
        // 2. Same-analysis parameter edit (`.tran 1u 1m` -> `.tran 1u 5m`) flags stale plot via
        //    `outdated_result_notice()`, and 12-color palette gives distinct colors on 3x4 DC.
        assert!(TRACE_PALETTE.len() >= 12);
        let mut stale_sim = SpiceSimState::default();
        stale_sim.load_schematic_deck(
            PathBuf::from("/tmp/stale_same.kicad_sch"),
            "StaleSame\nV1 in 0 5\nR1 in 0 1k\n.tran 1u 1m\n.end\n".into(),
        );
        stale_sim.set_run_result(Ok(SpiceRunResult::default()));
        assert!(stale_sim.outdated_result_notice().is_none());
        stale_sim
            .apply_custom_analysis_command(".tran 1u 5m", "")
            .expect("edit same-type tran stop");
        assert!(
            stale_sim.outdated_result_notice().is_some_and(|m| m.contains("press Run")),
            "editing .tran 1u 1m -> 5m must flag outdated plot"
        );

        // Regression #30: sub-nA / pA / fA currents must use 100% of plot height
        // instead of flattening behind a 1e-9 span floor, while constant 5 V stays widened ±1 V.
        for peak in [1e-9_f64, 500e-12, 100e-12, 10e-12, 0.5e-12, 50e-15] {
            let pa_wf = SpiceWaveform {
                name: "i(V1)".into(),
                x_label: "time".into(),
                x: vec![0.0, 1e-3],
                y: vec![0.0, peak],
                phase_deg: Vec::new(),
                visible: true,
                color: 0x76e0c3,
            };
            let pf = PlotFrame::compute_xy(&[pa_wf], 0.0, 1.0, 0.0, 1.0, 0.0, 10.0, 100.0, 100.0).unwrap();
            assert!((pf.y_to_px(0.0) - 110.0).abs() < 1e-6, "peak={peak} bottom must map to 110");
            assert!((pf.y_to_px(peak) - 10.0).abs() < 1e-6, "peak={peak} top must map to 10");
            // Y zoom [0.25, 0.75] on 0..10 pA still zooms cleanly to 2.5..7.5 pA.
            let pzf = PlotFrame::compute_xy(
                &[SpiceWaveform {
                    name: "i(V1)".into(),
                    x_label: "time".into(),
                    x: vec![0.0, 1e-3],
                    y: vec![0.0, peak],
                    phase_deg: Vec::new(),
                    visible: true,
                    color: 0x76e0c3,
                }],
                0.0,
                1.0,
                0.25,
                0.75,
                0.0,
                10.0,
                100.0,
                100.0,
            )
            .unwrap();
            assert!((pzf.min_y - 0.25 * peak).abs() <= 1e-6 * peak);
            assert!((pzf.max_y - 0.75 * peak).abs() <= 1e-6 * peak);
        }
        let flat_5v = SpiceWaveform {
            name: "v(in)".into(),
            x_label: "time".into(),
            x: vec![0.0, 1e-3],
            y: vec![5.0, 5.0 + 1e-15],
            phase_deg: Vec::new(),
            visible: true,
            color: 0x76e0c3,
        };
        let flat_f = PlotFrame::compute_xy(&[flat_5v], 0.0, 1.0, 0.0, 1.0, 0.0, 10.0, 100.0, 100.0).unwrap();
        assert!((flat_f.min_y - 4.0).abs() < 1e-6 && (flat_f.max_y - 6.0).abs() < 1e-6);

        // Zoomed pA / fA / sub-aA tick labels stay distinct:
        for peak in [0.5e-12_f64, 1.0e-15, 1.0e-20] {
            let zmin = 0.49995 * peak;
            let zmax = 0.50005 * peak;
            let step = (zmax - zmin) / 4.0;
            let labels: std::collections::HashSet<String> = (0..=4)
                .map(|i| fmt_eng_to(zmin + (i as f64) * step, step))
                .collect();
            assert_eq!(labels.len(), 5, "all 5 zoomed ticks must be distinct for peak={peak}: {labels:?}");
        }

        // Regression #31 (`editUserDefinedSignals`):
        // 1. Linear grid tick zero-snapping turns `-0.6..1.8 V` residual (`2.22e-16`) AND
        //    simulated `±2.5 pA` sine asymmetry (`-2.4999e-12..2.499903e-12`, middle `1.5e-18`)
        //    into `"0"`, while `1 Hz..1 GHz` Bode summary keeps `"1.000 Hz"` untouched.
        let y_step = (1.8_f64 - (-0.6_f64)) / 4.0;
        let zero_tick = snap_linear_grid_tick(1.8_f64 - 0.75 * (1.8_f64 - (-0.6_f64)), y_step);
        assert_eq!(fmt_eng_to(zero_tick, y_step), "0");
        let pa_lo = -2.4999e-12_f64;
        let pa_hi = 2.499903e-12_f64;
        let pa_step = (pa_hi - pa_lo) / 4.0;
        let pa_mid = snap_linear_grid_tick(pa_hi - 0.5 * (pa_hi - pa_lo), pa_step);
        assert_eq!(fmt_eng_to(pa_mid, pa_step), "0");
        let wide_bode = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![1.0, 1e9],
            y: vec![1.0, 0.1],
            phase_deg: vec![0.0, -90.0],
            visible: true,
            color: 0x76e0c3,
        };
        let wide_sum = waveform_range_summary_xy(&[wide_bode], true, 0.0, 1.0, 0.0, 1.0).unwrap();
        assert!(wide_sum.contains("1.000 Hz"), "broad Bode 1 Hz min must not snap to 0: {wide_sum}");

        // 2. `parse_user_defined_signals` & `SpiceSimState::apply_user_defined_signals` round-trip
        //    with `.wbk` `user_defined_signals` and ngspice calculated trace execution.
        assert_eq!(parse_user_defined_signals(""), Ok(Vec::new()));
        assert_eq!(
            parse_user_defined_signals("V(out)-V(in); V(out)*2"),
            Ok(vec!["V(out)-V(in)".to_string(), "V(out)*2".to_string()])
        );
        assert!(parse_user_defined_signals("V(out").is_err(), "unclosed paren");
        assert!(parse_user_defined_signals(".tran 1u 1m").is_err(), "directive refused");
        assert!(parse_user_defined_signals("V(a); v(a)").is_err(), "duplicate refused");

        let mut uds_sim = SpiceSimState::default();
        let (chg1, _) = uds_sim.apply_user_defined_signals("V(in)*2; V(out)-V(in)").unwrap();
        assert!(chg1);
        assert_eq!(uds_sim.user_defined_signals_text(), "V(in)*2; V(out)-V(in)");
        let (chg_noop, _) = uds_sim.apply_user_defined_signals("V(in)*2; V(out)-V(in)").unwrap();
        assert!(!chg_noop);
        let uds_wbk_str = uds_sim.save_workbook_json();
        let uds_wbk: serde_json::Value = serde_json::from_str(&uds_wbk_str).unwrap();
        assert_eq!(uds_wbk["user_defined_signals"], serde_json::json!(["V(in)*2", "V(out)-V(in)"]));
        let mut uds_reloaded = SpiceSimState::default();
        uds_reloaded.load_workbook_json(&uds_wbk_str).unwrap();
        assert_eq!(uds_reloaded.user_defined_signals, vec!["V(in)*2".to_string(), "V(out)-V(in)".to_string()]);
        // Removing a user-defined signal also prunes it from `custom_probes`.
        uds_reloaded.ui.borrow_mut().custom_probes = vec!["in".into(), "V(in)*2".into()];
        let (chg2, _) = uds_reloaded.apply_user_defined_signals("V(out)-V(in)").unwrap();
        assert!(chg2);
        assert_eq!(uds_reloaded.custom_probes(), vec!["in".to_string()]);

        // 3. Real ngspice execution of calculated user-defined signal expressions on a plain deck
        //    (without pre-existing `.save all`): spaced arithmetic, leading `(`, product, `abs()`.
        if find_ngspice().is_ok() {
            let plain_div = "PlainUds\nV1 in 0 5\nR1 in out 1k\nR2 out 0 1k\n.tran 1u 10u\n.end\n";
            let exprs = vec![
                "v(in) - v(out)".to_string(),
                "(v(in) - v(out)) / 1k".to_string(),
                "(v(in) + v(out)) / 2".to_string(),
                "V(in) * I(V1)".to_string(),
                "abs(v(out))".to_string(),
            ];
            let run_deck = apply_tuner_and_probes(plain_div, SpiceAnalysis::Transient, &[], &exprs);
            assert!(run_deck.contains(".save all"), "calculated probes must auto-insert .save all");
            let res = run_ngspice(&run_deck).expect("real ngspice calculated user-defined signals");
            assert_eq!(res.waveforms.len(), 5, "all 5 calculated expressions must plot: {:?}", res.waveforms.iter().map(|w| &w.name).collect::<Vec<_>>());
            assert!((res.waveforms[0].y[0] - 2.5).abs() < 1e-3);
            assert_eq!(res.waveforms[1].name, "(v(in)-v(out))/1k");
            assert!((res.waveforms[1].y[0] - 2.5e-3).abs() < 1e-5);
            assert_eq!(res.waveforms[2].name, "(v(in)+v(out))/2");
            assert!((res.waveforms[2].y[0] - 3.75).abs() < 1e-3);
            assert!((res.waveforms[3].y[0] - (-12.5e-3)).abs() < 1e-4);
            assert!((res.waveforms[4].y[0] - 2.5).abs() < 1e-3);

            // Regression #32: bare node names with `/` or `-` (`out-1`, `/out`)
            // stay wrapped as `v(...)`, and a partial `.save v(in)` still inserts `.save all` for
            // calculated expressions so `v(in) - v(out)` plots 2.5 V.
            let partial_save = "PartialSave\nV1 in 0 5\nR1 in out 1k\nR2 out 0 1k\nR3 out /out 1k\nR4 out out-1 1k\n.save v(in)\n.tran 1u 10u\n.end\n";
            let ps_probes = vec!["out-1".into(), "/out".into(), "v(in) - v(out)".into()];
            let ps_deck = apply_tuner_and_probes(partial_save, SpiceAnalysis::Transient, &[], &ps_probes);
            assert!(ps_deck.contains(".save all"));
            assert!(ps_deck.contains(".print tran v(out-1)"));
            assert!(ps_deck.contains(".print tran v(/out)"));
            let ps_res = run_ngspice(&ps_deck).expect("partial .save + punctuated nodes");
            assert_eq!(ps_res.waveforms.len(), 3);
            for wf in &ps_res.waveforms {
                assert!((wf.y[0] - 2.5).abs() < 1e-3, "expected 2.5 V for {}, got {}", wf.name, wf.y[0]);
            }

            // Regression #33:
            // 1. Paren-free USER expressions (`out*2`, `time*2`, `in-out`) plot via expression path
            //    when listed in `user_defined_signals`.
            let pf_user = vec!["out*2".to_string(), "time*2".to_string(), "in-out".to_string()];
            let pf_deck = apply_tuner_and_probes_with_user_signals(
                plain_div,
                SpiceAnalysis::Transient,
                &[],
                &pf_user,
                &pf_user,
            );
            let pf_res = run_ngspice(&pf_deck).expect("paren-free user expressions");
            assert_eq!(pf_res.waveforms.len(), 3);
            assert!((pf_res.waveforms[0].y[0] - 5.0).abs() < 1e-3, "out*2 = 5 V");
            assert!((pf_res.waveforms[1].y.last().copied().unwrap_or(0.0) - 20e-6).abs() < 1e-7, "time*2 at 10us = 20us");
            assert!((pf_res.waveforms[2].y[0] - 2.5).abs() < 1e-3, "in-out = 2.5 V");

            // 2. Spaced signal (`v(in) - v(out)`) does not duplicate on Save -> Reopen.
            let mut sp_sim = SpiceSimState::default();
            sp_sim.load_schematic_deck(PathBuf::from("/tmp/sp_uds.kicad_sch"), plain_div.into());
            sp_sim.apply_user_defined_signals("v(in) - v(out)").unwrap();
            sp_sim.ui.borrow_mut().custom_probes = vec!["v(in)".into(), "v(in) - v(out)".into()];
            let sp_res = run_ngspice(&sp_sim.effective_deck()).expect("spaced user expr run");
            assert_eq!(sp_res.waveforms.len(), 2);
            sp_sim.set_run_result(Ok(sp_res));
            let sp_wbk: serde_json::Value = serde_json::from_str(&sp_sim.save_workbook_json()).unwrap();
            let sp_traces = sp_wbk["tabs"][0]["traces"].as_array().unwrap();
            assert_eq!(sp_traces.len(), 2, "spaced signal must not duplicate on save: {sp_traces:?}");
            assert_eq!(sp_traces[1]["signal"], "v(in) - v(out)");

            // 3. Unplottable expression (`v(in) > 2`) alongside a valid trace warns cleanly.
            let gt_probes = vec!["v(in)".into(), "v(in) > 2".into()];
            let gt_deck = apply_tuner_and_probes_with_user_signals(
                plain_div,
                SpiceAnalysis::Transient,
                &[],
                &gt_probes,
                &["v(in) > 2".into()],
            );
            let gt_out = run_ngspice_cancellable(&gt_deck, None, None);
            assert!(
                gt_out.warning.is_some(),
                "unplottable v(in) > 2 alongside v(in) must emit a warning"
            );

            // 4. `USER out-1` (`out - 1` = 1.5 V) vs `NODES v(out-1)` (node `out-1` = 2.5 V)
            //    stay completely distinct across chip toggling, Run, Save, and Open.
            let mut col_sim = SpiceSimState::default();
            col_sim.load_schematic_deck(PathBuf::from("/tmp/col_uds.kicad_sch"), partial_save.into());
            col_sim.apply_user_defined_signals("out-1").unwrap();
            col_sim.ui.borrow_mut().custom_probes = vec!["out-1".into()];
            // `NODES v(out-1)` must NOT appear active when only `USER out-1` is probed.
            assert!(!probe_matches_signal("out-1", "v(out-1)", &col_sim.user_defined_signals));
            // Clicking `NODES v(out-1)` adds `v(out-1)` alongside `out-1`.
            toggle_node_probe_in_list(
                &mut col_sim.ui.borrow_mut().custom_probes,
                &[],
                "out-1",
                &col_sim.user_defined_signals,
            );
            assert_eq!(col_sim.custom_probes(), vec!["out-1".to_string(), "v(out-1)".to_string()]);
            // Run-style deck (same as `pane.rs::run_spice_simulation`) matches `effective_deck()`.
            let (run_an, run_base) = prepare_run_deck(
                partial_save,
                col_sim.analysis_overridden.then_some(col_sim.analysis),
                col_sim.analysis,
                col_sim.workbook_directive.as_deref(),
                &col_sim.workbook_extra_directives,
            );
            let run_built = apply_tuner_and_probes_with_user_signals(
                &run_base,
                run_an,
                &col_sim.tuner_overrides(),
                &col_sim.custom_probes(),
                &col_sim.user_defined_signals,
            );
            assert_eq!(run_built, col_sim.effective_deck());
            let col_res = run_ngspice(&run_built).expect("USER out-1 + NODES v(out-1)");
            assert_eq!(col_res.waveforms.len(), 2);
            assert!((col_res.waveforms[0].y[0] - 1.5).abs() < 1e-3, "USER out-1 = 1.5 V");
            assert!((col_res.waveforms[1].y[0] - 2.5).abs() < 1e-3, "NODES v(out-1) = 2.5 V");
            col_sim.set_run_result(Ok(col_res));
            let saved_col = col_sim.save_workbook_json();
            let saved_col_v: serde_json::Value = serde_json::from_str(&saved_col).unwrap();
            let saved_col_traces = saved_col_v["tabs"][0]["traces"].as_array().unwrap();
            assert_eq!(saved_col_traces.len(), 2, "both USER out-1 and NODES v(out-1) must save");
            assert_eq!(saved_col_traces[0]["signal"], "out-1");
            assert_eq!(saved_col_traces[1]["signal"], "v(out-1)");
            // Re-open workbook and verify both curves & independent toggling survive.
            let mut reopen_col = SpiceSimState::default();
            reopen_col.load_schematic_deck(PathBuf::from("/tmp/col_uds.kicad_sch"), partial_save.into());
            reopen_col.load_workbook_json(&saved_col).unwrap();
            assert_eq!(reopen_col.user_defined_signals, vec!["out-1".to_string()]);
            assert_eq!(reopen_col.custom_probes(), vec!["out-1".to_string(), "v(out-1)".to_string()]);
            let reopen_res = run_ngspice(&reopen_col.effective_deck()).expect("reopen run");
            assert_eq!(reopen_res.waveforms.len(), 2);
            assert!((reopen_res.waveforms[0].y[0] - 1.5).abs() < 1e-3);
            assert!((reopen_res.waveforms[1].y[0] - 2.5).abs() < 1e-3);
            // Independent toggle off `USER out-1` leaves `v(out-1)`; toggle `USER out-1` back on
            // then toggle off `NODES v(out-1)` leaves `out-1`.
            toggle_user_probe_in_list(
                &mut reopen_col.ui.borrow_mut().custom_probes,
                &[],
                "out-1",
                &reopen_col.user_defined_signals,
            );
            assert_eq!(reopen_col.custom_probes(), vec!["v(out-1)".to_string()]);
            toggle_user_probe_in_list(
                &mut reopen_col.ui.borrow_mut().custom_probes,
                &[],
                "out-1",
                &reopen_col.user_defined_signals,
            );
            toggle_node_probe_in_list(
                &mut reopen_col.ui.borrow_mut().custom_probes,
                &[],
                "out-1",
                &reopen_col.user_defined_signals,
            );
            assert_eq!(reopen_col.custom_probes(), vec!["out-1".to_string()]);
            // Spaced definition (`out - 1`) with compact trace (`out-1`) still routes as USER
            // expression and prunes cleanly when deleted.
            let mut spaced_def = SpiceSimState::default();
            spaced_def.load_schematic_deck(PathBuf::from("/tmp/sp_def.kicad_sch"), partial_save.into());
            spaced_def.apply_user_defined_signals("out - 1").unwrap();
            spaced_def.ui.borrow_mut().custom_probes = vec!["out-1".into(), "v(out-1)".into()];
            let sd_res = run_ngspice(&spaced_def.effective_deck()).expect("spaced def + compact trace");
            assert_eq!(sd_res.waveforms.len(), 2);
            assert!((sd_res.waveforms[0].y[0] - 1.5).abs() < 1e-3);
            assert!((sd_res.waveforms[1].y[0] - 2.5).abs() < 1e-3);
            spaced_def.apply_user_defined_signals("").unwrap();
            assert_eq!(spaced_def.custom_probes(), vec!["v(out-1)".to_string()]);

            // 5. Compound `I(...)` and `V(...)` expressions (including two-node `V(a,b)` and
            //    literal `0+I(V1)*2` beside `I(V1)*2`) evaluate accurately across TRAN/AC/DC
            //    and round-trip cleanly through Save -> Open.
            let cmp_tran = "CmpDiv\nV1 /in 0 5 AC 5\nR1 /in /out 1k\nR2 /out 0 1k\n.tran 1u 10u\n.end\n";
            let cmp_ac = "CmpDivAc\nV1 /in 0 5 AC 5\nR1 /in /out 1k\nR2 /out 0 1k\n.ac lin 3 1k 2k\n.end\n";
            let cmp_dc = "CmpDivDc\nV1 /in 0 5\nR1 /in /out 1k\nR2 /out 0 1k\n.dc V1 5 5 1\n.end\n";
            let cases: &[(&str, f64)] = &[
                ("I(V1)*2", -5e-3),
                ("I(V1) * V(/in)", -12.5e-3),
                ("V(/in,/out)*2", 5.0),
                ("V(/in,/out)-V(/out)", 0.0),
                ("V(/out)+V(/in,/out)*2", 7.5),
                ("V(/out)-V(/in,/out)", 0.0),
                ("V(/in)*V(/in,/out)", 12.5),
                ("V(/in)/V(/in,/out)", 2.0),
            ];
            let probes: Vec<String> = cases.iter().map(|(s, _)| (*s).to_string()).collect();
            for (deck_src, mode, is_ac) in [
                (cmp_tran, SpiceAnalysis::Transient, false),
                (cmp_dc, SpiceAnalysis::DcSweep, false),
                (cmp_ac, SpiceAnalysis::AcSweep, true),
            ] {
                let d = apply_tuner_and_probes_with_user_signals(deck_src, mode, &[], &probes, &probes);
                let out = run_ngspice_cancellable_with_compat(&d, None, NgspiceCompatMode::default(), None);
                assert!(out.warning.is_none(), "unexpected warning in {mode:?}: {:?}", out.warning);
                let res = out.result.expect("compound expression run");
                assert_eq!(res.waveforms.len(), cases.len(), "waveform count in {mode:?}");
                for (wf, (expr, expected)) in res.waveforms.iter().zip(cases.iter()) {
                    let expected_compact: String = expr.split_whitespace().collect();
                    assert_eq!(
                        wf.name.to_ascii_lowercase(),
                        expected_compact.to_ascii_lowercase(),
                        "restored name in {mode:?}"
                    );
                    let got = if is_ac {
                        // Complex magnitude is non-negative (`|expected|`).
                        wf.y[0]
                    } else {
                        wf.y[0]
                    };
                    let want = if is_ac { expected.abs() } else { *expected };
                    assert!(
                        (got - want).abs() < 1e-3,
                        "{mode:?} {expr}: expected {want}, got {got}"
                    );
                }
            }
            // Literal `0+I(V1)*2` beside `I(V1)*2` must stay distinct on Run -> Save -> Open.
            let mut zp_sim = SpiceSimState::default();
            zp_sim.load_schematic_deck(PathBuf::from("/tmp/zp_uds.kicad_sch"), cmp_tran.into());
            zp_sim.apply_user_defined_signals("I(V1)*2; 0+I(V1)*2").unwrap();
            zp_sim.ui.borrow_mut().custom_probes = vec!["I(V1)*2".into(), "0+I(V1)*2".into()];
            let zp_res = run_ngspice_cancellable_with_compat(
                &zp_sim.effective_deck(),
                None,
                NgspiceCompatMode::default(),
                None,
            )
            .result
            .expect("0+I(V1)*2 beside I(V1)*2");
            assert_eq!(zp_res.waveforms.len(), 2);
            assert_eq!(zp_res.waveforms[0].name, "I(V1)*2");
            assert_eq!(zp_res.waveforms[1].name, "0+I(V1)*2");
            assert!((zp_res.waveforms[0].y[0] - (-5e-3)).abs() < 1e-5);
            assert!((zp_res.waveforms[1].y[0] - (-5e-3)).abs() < 1e-5);
            zp_sim.set_run_result(Ok(zp_res));
            let zp_wbk_str = zp_sim.save_workbook_json();
            let zp_wbk: serde_json::Value = serde_json::from_str(&zp_wbk_str).unwrap();
            let zp_traces = zp_wbk["tabs"][0]["traces"].as_array().unwrap();
            assert_eq!(zp_traces.len(), 2, "must not collapse 0+I(V1)*2 and I(V1)*2");
            assert_eq!(zp_traces[0]["signal"], "I(V1)*2");
            assert_eq!(zp_traces[1]["signal"], "0+I(V1)*2");
            let mut zp_reopen = SpiceSimState::default();
            zp_reopen.load_schematic_deck(PathBuf::from("/tmp/zp_uds.kicad_sch"), cmp_tran.into());
            zp_reopen.load_workbook_json(&zp_wbk_str).unwrap();
            assert_eq!(
                zp_reopen.custom_probes(),
                vec!["I(V1)*2".to_string(), "0+I(V1)*2".to_string()]
            );

            // 6. Lone `V(/in,/out)` and quoted `"/out"-V(/in,/out)` restore exact requested
            //    names, save once, and reopen cleanly without crashing ngspice.
            for sig in ["V(/in,/out)", "\"/out\"-V(/in,/out)"] {
                let mut ns_sim = SpiceSimState::default();
                ns_sim.load_schematic_deck(PathBuf::from("/tmp/ns_uds.kicad_sch"), cmp_tran.into());
                ns_sim.apply_user_defined_signals(sig).unwrap();
                ns_sim.ui.borrow_mut().custom_probes = vec![sig.into()];
                let ns_res = run_ngspice_cancellable_with_compat(
                    &ns_sim.effective_deck(),
                    None,
                    NgspiceCompatMode::default(),
                    None,
                )
                .result
                .expect("name-restoration first run");
                assert_eq!(ns_res.waveforms.len(), 1, "1 curve for {sig}");
                assert_eq!(ns_res.waveforms[0].name, sig, "exact restored name for {sig}");
                ns_sim.set_run_result(Ok(ns_res));
                let ns_wbk_str = ns_sim.save_workbook_json();
                let ns_wbk: serde_json::Value = serde_json::from_str(&ns_wbk_str).unwrap();
                let ns_traces = ns_wbk["tabs"][0]["traces"].as_array().unwrap();
                assert_eq!(ns_traces.len(), 1, "1 saved trace for {sig}: {ns_traces:?}");
                assert_eq!(ns_traces[0]["signal"], sig);
                let mut ns_reopen = SpiceSimState::default();
                ns_reopen.load_schematic_deck(PathBuf::from("/tmp/ns_uds.kicad_sch"), cmp_tran.into());
                ns_reopen.load_workbook_json(&ns_wbk_str).unwrap();
                let ns_res2 = run_ngspice_cancellable_with_compat(
                    &ns_reopen.effective_deck(),
                    None,
                    NgspiceCompatMode::default(),
                    None,
                )
                .result
                .expect("name-restoration reopen run");
                assert_eq!(ns_res2.waveforms.len(), 1, "1 curve after reopen for {sig}");
                assert_eq!(ns_res2.waveforms[0].name, sig);
            }

            // 7. Missing vector inside compound `v(nosuch)*2` drops cleanly without breaking
            //    full-name restoration on sibling `V(/in,/out)-V(/out)` and `V(/in,/out)-V(/in)`
            //   .
            let sib_probes = vec![
                "V(/in,/out)-V(/out)".to_string(),
                "V(/in,/out)-V(/in)".to_string(),
                "v(nosuch)*2".to_string(),
            ];
            for (deck_src, mode) in [(cmp_tran, SpiceAnalysis::Transient), (cmp_dc, SpiceAnalysis::DcSweep)] {
                let sib_deck = apply_tuner_and_probes_with_user_signals(
                    deck_src,
                    mode,
                    &[],
                    &sib_probes,
                    &sib_probes,
                );
                let sib_out = run_ngspice_cancellable_with_compat(
                    &sib_deck,
                    None,
                    NgspiceCompatMode::default(),
                    None,
                );
                let sib_res = sib_out.result.expect("siblings with v(nosuch)*2");
                assert_eq!(sib_res.waveforms.len(), 2);
                assert_eq!(sib_res.waveforms[0].name, "V(/in,/out)-V(/out)");
                assert_eq!(sib_res.waveforms[1].name, "V(/in,/out)-V(/in)");
                assert!((sib_res.waveforms[0].y[0] - 0.0).abs() < 1e-3);
                assert!((sib_res.waveforms[1].y[0] - (-2.5)).abs() < 1e-3);
            }

            // 8. Missing-current disambiguation:
            //    (a) Valid `I(V1)*2` + invalid `V(V1)*2` keeps `I(V1)*2` and sibling full names.
            //    (b) Invalid `I(nosuch)*2` ("or i(nosuch) is not available") drops cleanly.
            for (deck_src, mode) in [
                (cmp_tran, SpiceAnalysis::Transient),
                (cmp_dc, SpiceAnalysis::DcSweep),
                (cmp_ac, SpiceAnalysis::AcSweep),
            ] {
                let iv_probes = vec![
                    "I(V1)*2".to_string(),
                    "V(V1)*2".to_string(),
                    "V(/in,/out)-V(/out)".to_string(),
                    "V(/in,/out)-V(/in)".to_string(),
                ];
                let iv_deck = apply_tuner_and_probes_with_user_signals(
                    deck_src,
                    mode,
                    &[],
                    &iv_probes,
                    &iv_probes,
                );
                let iv_res = run_ngspice_cancellable_with_compat(
                    &iv_deck,
                    None,
                    NgspiceCompatMode::default(),
                    None,
                )
                .result
                .expect("I(V1)*2 + V(V1)*2");
                assert_eq!(iv_res.waveforms.len(), 3, "{mode:?} I(V1)*2 + siblings");
                assert_eq!(iv_res.waveforms[0].name, "I(V1)*2");
                assert_eq!(iv_res.waveforms[1].name, "V(/in,/out)-V(/out)");
                assert_eq!(iv_res.waveforms[2].name, "V(/in,/out)-V(/in)");

                let in_probes = vec![
                    "V(/in,/out)-V(/out)".to_string(),
                    "I(nosuch)*2".to_string(),
                    "V(/in,/out)-V(/in)".to_string(),
                ];
                let in_deck = apply_tuner_and_probes_with_user_signals(
                    deck_src,
                    mode,
                    &[],
                    &in_probes,
                    &in_probes,
                );
                let in_res = run_ngspice_cancellable_with_compat(
                    &in_deck,
                    None,
                    NgspiceCompatMode::default(),
                    None,
                )
                .result
                .expect("I(nosuch)*2 with siblings");
                assert_eq!(in_res.waveforms.len(), 2, "{mode:?} siblings with I(nosuch)*2");
                assert_eq!(in_res.waveforms[0].name, "V(/in,/out)-V(/out)");
                assert_eq!(in_res.waveforms[1].name, "V(/in,/out)-V(/in)");
            }

            // 9. `min`/`max` with hierarchical `/` nets:
            //    quotes hierarchical `v(...)` args for ngspice, restores typed names, and
            //    round-trips cleanly through Save -> Open without garbling siblings.
            let mm_cases: &[(&str, f64)] = &[
                ("max(V(/in),V(/out))", 5.0),
                ("min(V(/in),V(/out))", 2.5),
                ("max(min(V(/in),V(/out)),1)", 2.5),
                ("max(V(/in,/out),V(/out))", 2.5),
                ("2*max(V(/in),V(/out))-V(/in,/out)", 7.5),
            ];
            for (deck_src, mode) in [(cmp_tran, SpiceAnalysis::Transient), (cmp_dc, SpiceAnalysis::DcSweep)] {
                let mut mm_sim = SpiceSimState::default();
                mm_sim.load_schematic_deck(PathBuf::from("/tmp/mm_uds.kicad_sch"), deck_src.into());
                let mut all_exprs: Vec<String> = vec!["V(/in,/out)-V(/out)".into()];
                all_exprs.extend(mm_cases.iter().map(|(e, _)| (*e).to_string()));
                all_exprs.push("V(/in,/out)-V(/in)".into());
                mm_sim.apply_user_defined_signals(&all_exprs.join("; ")).unwrap();
                mm_sim.ui.borrow_mut().custom_probes = all_exprs.clone();
                mm_sim.analysis = mode;
                let mm_out = run_ngspice_cancellable_with_compat(
                    &mm_sim.effective_deck(),
                    None,
                    NgspiceCompatMode::default(),
                    None,
                );
                assert!(mm_out.warning.is_none(), "{mode:?} min/max warning: {:?}", mm_out.warning);
                let mm_res = mm_out.result.expect("min/max run");
                assert_eq!(mm_res.waveforms.len(), all_exprs.len());
                for (wf, want_name) in mm_res.waveforms.iter().zip(all_exprs.iter()) {
                    assert_eq!(&wf.name, want_name, "{mode:?} restored name");
                }
                for (idx, (expr, want_v)) in mm_cases.iter().enumerate() {
                    let got = mm_res.waveforms[idx + 1].y[0];
                    assert!((got - want_v).abs() < 1e-3, "{mode:?} {expr}: expected {want_v}, got {got}");
                }
                mm_sim.set_run_result(Ok(mm_res));
                let mm_wbk_str = mm_sim.save_workbook_json();
                let mm_wbk: serde_json::Value = serde_json::from_str(&mm_wbk_str).unwrap();
                let mm_traces = mm_wbk["tabs"][0]["traces"].as_array().unwrap();
                assert_eq!(mm_traces.len(), all_exprs.len(), "{mode:?} saved trace count");
                let mut mm_reopen = SpiceSimState::default();
                mm_reopen.load_schematic_deck(PathBuf::from("/tmp/mm_uds.kicad_sch"), deck_src.into());
                mm_reopen.load_workbook_json(&mm_wbk_str).unwrap();
                let mm_res2 = run_ngspice_cancellable_with_compat(
                    &mm_reopen.effective_deck(),
                    None,
                    NgspiceCompatMode::default(),
                    None,
                )
                .result
                .expect("min/max reopen run");
                assert_eq!(mm_res2.waveforms.len(), all_exprs.len());
                for (wf, want_name) in mm_res2.waveforms.iter().zip(all_exprs.iter()) {
                    assert_eq!(&wf.name, want_name);
                }
            }

            // 10. Non-identifier net names (`+5V`, `3V3`, `Net-_R1-Pad1_`) inside `min`/`max`
            //     and two-pass ordered header recovery beside unparseable formulas
            //     (`foo(V(/in))`, `V(/in)*/2`, `V(/in)>2`, `pow(V(/in),2)`).
            let special_nets_deck = "SpecNets\nV1 vcc 0 1.5\nV2 +5V 0 2.0\nV3 3V3 0 3.3\nR1 +5V Net-_R1-Pad1_ 1k\nR2 Net-_R1-Pad1_ 0 1k\n.tran 1u 10u\n.end\n";
            let special_cases: &[(&str, f64)] = &[
                ("max(V(vcc),V(+5V))", 2.0),
                ("max(V(vcc),V(3V3))", 3.3),
                ("max(V(+5V),V(Net-_R1-Pad1_))", 2.0),
            ];
            let special_probes: Vec<String> = special_cases.iter().map(|(s, _)| (*s).to_string()).collect();
            let spn_deck = apply_tuner_and_probes_with_user_signals(
                special_nets_deck,
                SpiceAnalysis::Transient,
                &[],
                &special_probes,
                &special_probes,
            );
            let spn_res = run_ngspice_cancellable_with_compat(
                &spn_deck,
                None,
                NgspiceCompatMode::default(),
                None,
            )
            .result
            .expect("non-identifier nets in max()");
            assert_eq!(spn_res.waveforms.len(), 3);
            for (wf, (expr, want)) in spn_res.waveforms.iter().zip(special_cases.iter()) {
                assert_eq!(wf.name, *expr);
                assert!((wf.y[0] - want).abs() < 1e-3, "{expr}: expected {want}, got {}", wf.y[0]);
            }

            // Two-pass ordered recovery unit check: `[A, B, C]` where `A` and `B` share 15 chars.
            let amb_probes = vec![
                "0+v(/in,/out)-v(/out)".to_string(),
                "0+v(/in,/out)-v(/in)".to_string(),
                "v(in)".to_string(),
            ];
            let amb_one = match_ordered_sweep_headers(
                &amb_probes,
                &["0+v(/in,/out)-v".to_string(), "v(in)".to_string()],
            );
            assert_eq!(amb_one, vec![None, Some("v(in)")]);
            let amb_all = match_ordered_sweep_headers(
                &amb_probes,
                &["0+v(/in,/out)-v".to_string(), "0+v(/in,/out)-v".to_string(), "v(in)".to_string()],
            );
            assert_eq!(
                amb_all,
                vec![
                    Some("0+v(/in,/out)-v(/out)"),
                    Some("0+v(/in,/out)-v(/in)"),
                    Some("v(in)")
                ]
            );

            // Live ngspice: unparseable formulas (`foo(V(/in))`, `V(/in)*/2`, `V(/in)>2`, `pow(V(/in),2)`)
            // between two 15-char-colliding siblings must preserve both sibling names and Save cleanly.
            for bad in ["foo(V(/in))", "V(/in)*/2", "V(/in)>2", "pow(V(/in),2)"] {
                let mut bad_sim = SpiceSimState::default();
                bad_sim.load_schematic_deck(PathBuf::from("/tmp/bad_sib.kicad_sch"), cmp_tran.into());
                let exprs = vec![
                    "V(/in,/out)-V(/out)".to_string(),
                    bad.to_string(),
                    "V(/in,/out)-V(/in)".to_string(),
                ];
                bad_sim.apply_user_defined_signals(&exprs.join("; ")).unwrap();
                bad_sim.ui.borrow_mut().custom_probes = exprs.clone();
                let bad_res = run_ngspice_cancellable_with_compat(
                    &bad_sim.effective_deck(),
                    None,
                    NgspiceCompatMode::default(),
                    None,
                )
                .result
                .expect("unparseable formula between siblings");
                assert_eq!(bad_res.waveforms.len(), 2, "bad={bad}");
                assert_eq!(bad_res.waveforms[0].name, "V(/in,/out)-V(/out)", "bad={bad}");
                assert_eq!(bad_res.waveforms[1].name, "V(/in,/out)-V(/in)", "bad={bad}");
                bad_sim.set_run_result(Ok(bad_res));
                let bad_wbk: serde_json::Value = serde_json::from_str(&bad_sim.save_workbook_json()).unwrap();
                let bad_traces = bad_wbk["tabs"][0]["traces"].as_array().unwrap();
                assert_eq!(bad_traces.len(), 3, "Save must write 3 traces (no truncated duplicates) for {bad}");
            }
        }
        // 3. Leading `.option` / `.save` before `.tran` picks `.tran` as Command, and untouched
        //    Apply checks equality BEFORE parsing (so even an unsupported directive is a no-op).
        let mut lead_sim = SpiceSimState::default();
        lead_sim.analysis = SpiceAnalysis::Transient;
        lead_sim.workbook_directive = Some(".option temp=127\n.save all\n.tran 1u 100u".into());
        let (lcmd, lopts) = lead_sim.current_analysis_command_parts();
        assert_eq!(lcmd, ".tran 1u 100u");
        assert_eq!(lopts, ".option temp=127");
        let (lchg, _) = lead_sim.apply_custom_analysis_command(&lcmd, &lopts).unwrap();
        assert!(!lchg);
        let mut expr_noop = SpiceSimState::default();
        expr_noop.analysis = SpiceAnalysis::Transient;
        expr_noop.workbook_directive = Some(".noise v(out) V1 dec 10 1 1k".into());
        let (ncmd, nopts) = expr_noop.current_analysis_command_parts();
        let (nchg, _) = expr_noop.apply_custom_analysis_command(&ncmd, &nopts).unwrap();
        assert!(!nchg, "untouched Apply must succeed before validation");
        // 4. Two-source `.dc` curve splitting on real ngspice output eliminates false diagonals,
        //    labels `[V2=...]`, preserves current/voltage units, saves base signal names once on
        //    Run -> Save -> Open -> Run, and splits constant-X single-point inner sweeps.
        if find_ngspice().is_ok() {
            let dc2_deck = "TwoSrcDC\nV1 in 0 0\nV2 ctrl 0 0\nR1 in out 1k\nR2 ctrl out 2k\n.dc V1 0 2 1 V2 0 2 1\n.print dc v(out) i(V1)\n.end\n";
            let dc2_res = run_ngspice(dc2_deck).expect("two-source DC ngspice");
            assert_eq!(dc2_res.waveforms.len(), 6, "2 probes x 3 outer steps = 6 monotonic curves");
            assert_eq!(dc2_res.waveforms[0].name, "v(out) [V2=0]");
            assert_eq!(dc2_res.waveforms[1].name, "v(out) [V2=1.000]");
            assert!(is_current_trace(&dc2_res.waveforms[3].name), "split current curve stays current");
            assert_eq!(track_signal_unit(&dc2_res.waveforms[3].name), "A");
            assert_eq!(dc2_res.waveforms[0].x, vec![0.0, 1.0, 2.0]);
            assert_eq!(dc2_res.waveforms[1].x, vec![0.0, 1.0, 2.0]);
            assert!((dc2_res.waveforms[1].y[0] - (1.0 / 3.0)).abs() < 1e-4);
            let mut dc2_sim = SpiceSimState::default();
            dc2_sim.analysis = SpiceAnalysis::DcSweep;
            dc2_sim.set_run_result(Ok(dc2_res));
            let dc2_wbk_str = dc2_sim.save_workbook_json();
            let dc2_wbk: serde_json::Value = serde_json::from_str(&dc2_wbk_str).unwrap();
            let traces = dc2_wbk["tabs"][0]["traces"].as_array().unwrap();
            assert_eq!(traces.len(), 2, "workbook save must deduplicate split DC curves to 2 base probes");
            assert_eq!(traces[0]["signal"], "v(out)");
            assert!(traces[1]["signal"].as_str().unwrap().eq_ignore_ascii_case("v1#branch")
                || traces[1]["signal"].as_str().unwrap().eq_ignore_ascii_case("i(V1)"));

            // Single-point inner DC sweep (`X=[0,0,0]`) splits into 3 single-point curves,
            // including when the outer sweep uses a `.param` expression (`[#1]..[#3]`).
            let dc_const_x = "ConstX\n.param vstart=0\nV1 in 0 0\nV2 ctrl 0 0\nR1 in out 1k\nR2 ctrl out 1k\n.dc V1 0 0 1 V2 {vstart} 2 1\n.print dc v(out)\n.end\n";
            let dc_cx_res = run_ngspice(dc_const_x).expect("constant-X nested DC ngspice");
            assert_eq!(dc_cx_res.waveforms.len(), 3, "constant-X nested DC splits into 3 1-point curves");
            assert_eq!(dc_cx_res.waveforms[0].name, "v(out) [#1]");
            assert_eq!(dc_cx_res.waveforms[0].x, vec![0.0]);
            assert!((dc_cx_res.waveforms[2].y[0] - 1.0).abs() < 1e-4);
        }

        // 3. Option `+` continuations with inline `;` / `//` comments, extra lines (`.ic`), and
        //    no-op Edit -> Apply:
        for cmt in ["; note", "// note"] {
            let mut opt_cont_sim = SpiceSimState::default();
            let orig_directive = format!(".tran 1u 100u\n.option method=gear {cmt}\n+ temp=127\n.ic v(out)=1");
            opt_cont_sim.analysis = SpiceAnalysis::Transient;
            opt_cont_sim.workbook_directive = Some(orig_directive.clone());
            let (init_cmd, init_opts) = opt_cont_sim.current_analysis_command_parts();
            assert_eq!(init_cmd, ".tran 1u 100u");
            assert_eq!(init_opts, ".option method=gear temp=127");
            // No-op Apply returns `changed = false` and preserves the original directive verbatim.
            let (changed_noop, _) = opt_cont_sim
                .apply_custom_analysis_command(&init_cmd, &init_opts)
                .expect("no-op apply succeeds");
            assert!(!changed_noop, "no-op apply must report unchanged so running sim is not canceled");
            assert_eq!(opt_cont_sim.workbook_directive.as_deref(), Some(orig_directive.as_str()));
            // Editing the stop time preserves `temp=127` (not commented out!) and `.ic v(out)=1`.
            let (changed_edit, _) = opt_cont_sim
                .apply_custom_analysis_command(".tran 1u 200u", &init_opts)
                .expect("edited apply preserves options and extra lines");
            assert!(changed_edit);
            assert_eq!(
                opt_cont_sim.workbook_directive.as_deref(),
                Some(".tran 1u 200u\n.option method=gear temp=127\n.ic v(out)=1")
            );
        }

        // 3. `apply_custom_analysis_command` + `current_analysis_command_parts` round-trip and
        //    immediate `self.deck` preview rebuild + workbook Save persistence.
        let mut edit_sim = SpiceSimState::default();
        edit_sim.load_schematic_deck(
            PathBuf::from("/tmp/edit_cmd.kicad_sch"),
            "EditCmd\nV1 in 0 5 AC 1\nR1 in 0 1k\n.tran 10u 1m\n.end\n".into(),
        );
        assert_eq!(edit_sim.current_analysis_command_parts(), (".tran 10u 1m".into(), String::new()));
        edit_sim
            .apply_custom_analysis_command(".ac dec 25 10 100k", "reltol=0.005")
            .expect("apply custom AC command");
        assert_eq!(edit_sim.analysis, SpiceAnalysis::AcSweep);
        assert!(edit_sim.deck.contains(".ac dec 25 10 100k"));
        assert!(edit_sim.deck.contains(".option reltol=0.005"));
        assert_eq!(
            edit_sim.current_analysis_command_parts(),
            (".ac dec 25 10 100k".into(), ".option reltol=0.005".into())
        );
        let edited_wbk: serde_json::Value = serde_json::from_str(&edit_sim.save_workbook_json()).unwrap();
        assert_eq!(edited_wbk["tabs"][0]["analysis"], "AC");
        assert_eq!(
            edited_wbk["tabs"][0]["commands"][0],
            ".ac dec 25 10 100k\n.option reltol=0.005"
        );

        let ramp = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "time".into(),
            x: vec![0.0, 1e-3],
            y: vec![0.0, 10.0],
            phase_deg: Vec::new(),
            visible: true,
            color: 0x76e0c3,
        };
        let f_full = PlotFrame::compute_xy(&[ramp.clone()], 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 100.0, 100.0).unwrap();
        let f_half = PlotFrame::compute_xy(&[ramp.clone()], 0.0, 1.0, 0.25, 0.75, 0.0, 0.0, 100.0, 100.0).unwrap();
        assert!((f_half.span_y - 0.5 * f_full.span_y).abs() < 1e-6);
        let png_vy = render_spice_plot_png_xy(&[ramp], false, true, true, true, 0.0, 1.0, 0.25, 0.75, None, 400, 200)
            .expect("Y-zoomed PNG export");
        assert!(png_vy.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Regression #24:
        // 1. Bode 1..10000 Hz zoomed [0.25, 0.75], pointer at u=0.25 -> 31.62 Hz (not 10 Hz),
        //    and right-hand phase axis reflects vertical zoom [-90..+90 deg].
        // 2. `tabs[0].showTrackCursor` Open/Save round-trip without adding spurious `false` to old workbooks.
        // 3. Noise-only schematic + same-mode `set_analysis(Transient)` rebuilds `self.deck` immediately.
        let bode_wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![1.0, 10.0, 100.0, 1000.0, 10000.0],
            y: vec![1.0, 1.0, 1.0, 1.0, 1.0],
            phase_deg: vec![0.0, -10.0, -45.0, -80.0, -90.0],
            visible: true,
            color: 0x76e0c3,
        };
        let mapped_frac = from_view(0.25, 0.25, 0.75);
        let bode_ro = compute_cursor_readout(&[bode_wf.clone()], mapped_frac, mapped_frac).unwrap();
        assert!((bode_ro.x1 - 10.0_f64.powf(1.5)).abs() < 0.05, "expected ~31.62 Hz, got {}", bode_ro.x1);
        let bode_track_line = format_track_cursor_readout(&bode_ro, true, f64::INFINITY);
        assert!(
            bode_track_line.contains("31.623 Hz")
                && bode_track_line.contains("0.00 dB")
                && bode_track_line.contains("-27.5°"),
            "Track Cursor readout must include frequency, dB and phase degrees: {bode_track_line}"
        );
        let bode_track_no_phase = format_track_cursor_readout(&bode_ro, false, f64::INFINITY);
        assert!(bode_track_no_phase.contains("0.00 dB") && !bode_track_no_phase.contains('°'));
        let bode_sum = waveform_range_summary_xy(&[bode_wf], true, 0.25, 0.75, 0.25, 0.75).unwrap();
        assert!(bode_sum.contains("-90°") && bode_sum.contains("+90°"), "expected zoomed phase range: {bode_sum}");

        let tc_wbk = r#"{"version":8,"tabs":[{"analysis":"TRAN","commands":[".tran 1n 2u"],"traces":[],"dottedSecondary":true,"showTrackCursor":true}]}"#;
        let mut tc_sim = SpiceSimState::default();
        tc_sim.load_workbook_json(tc_wbk).unwrap();
        assert!(tc_sim.ui.borrow().track_cursor);
        let tc_saved: serde_json::Value = serde_json::from_str(&tc_sim.save_workbook_json()).unwrap();
        assert_eq!(tc_saved["tabs"][0]["showTrackCursor"], serde_json::json!(true));
        let old_no_tc = r#"{"version":8,"tabs":[{"analysis":"TRAN","commands":[".tran 1n 2u"],"traces":[],"dottedSecondary":true}]}"#;
        tc_sim.load_workbook_json(old_no_tc).unwrap();
        assert!(!tc_sim.ui.borrow().track_cursor);
        let old_saved: serde_json::Value = serde_json::from_str(&tc_sim.save_workbook_json()).unwrap();
        assert!(old_saved["tabs"][0].get("showTrackCursor").is_none(), "must not add showTrackCursor to untouched old wbk");

        let mut noise_click = SpiceSimState::default();
        noise_click.load_schematic_deck(
            PathBuf::from("/tmp/noise_click.kicad_sch"),
            "Noise\nV1 in 0 1 AC 1\nR1 in out 1k\nR2 out 0 1k\n.noise v(out) V1 dec 10 1 1k\n.end\n".into(),
        );
        assert_eq!(native_plot_analysis(&noise_click.deck), Some("Noise"));
        noise_click.set_analysis(SpiceAnalysis::Transient);
        assert!(noise_click.deck.contains(".tran 10u 1m"), "same-mode click on noise-only deck must rebuild preview: {}", noise_click.deck);

        // Regression #16: full-line `$ ...`, `$comment`, and `// ...` comments
        // between `.tran 1u 100u` and `+ 10u` are transparent continuation spacers in ngspice
        // (while `; note` breaks continuation and must not promote a following `+` line).
        for spacer in ["$ note", "$comment", "// note"] {
            let spaced = format!(
                "SpacedCont\nV1 in 0 5\nR1 in 0 1k\n.tran 1u 100u\n{spacer}\n+ 10u\n.print tran v(in)\n.end\n"
            );
            assert_eq!(
                find_analysis_command_in_deck(&spaced, SpiceAnalysis::Transient).as_deref(),
                Some(".tran 1u 100u\n+ 10u")
            );
            let (_, repl) = prepare_run_deck(
                &spaced,
                Some(SpiceAnalysis::Transient),
                SpiceAnalysis::Transient,
                Some(".tran 1n 2u"),
                &[],
            );
            assert!(!repl.contains("+ 10u"), "stale + 10u leaked across {spacer}: {repl}");
            if find_ngspice().is_ok() {
                let res = run_ngspice(&repl).expect("ngspice across comment spacer");
                let max_t = *res.waveforms[0].x.last().unwrap();
                assert!((max_t - 2e-6).abs() < 1e-7);
            }
        }
        let semi_deck = "Semi\nV1 in 0 5\nR1 in 0 1k\n.tran 1u 100u\n; note\n+ 10u\n.end\n";
        assert_eq!(
            find_analysis_command_in_deck(semi_deck, SpiceAnalysis::Transient).as_deref(),
            Some(".tran 1u 100u"),
            "`;` breaks continuation and must not promote following `+` line"
        );

        // UTF-8 non-ASCII probe names must never panic in `make_fresh_traces`.
        let mut utf8_sim = SpiceSimState::default();
        utf8_sim.ui.borrow_mut().custom_probes = vec!["aµ(x)".into(), "€(x)".into(), "P(R1)".into()];
        let utf8_saved: serde_json::Value =
            serde_json::from_str(&utf8_sim.save_workbook_json()).unwrap();
        let utf8_traces = utf8_saved["tabs"][0]["traces"].as_array().unwrap();
        assert_eq!(utf8_traces.len(), 3);
        assert_eq!(utf8_traces[0]["signal"], "aµ(x)");
        assert_eq!(utf8_traces[1]["signal"], "€(x)");
        assert_eq!(utf8_traces[2]["trace_type"], 272);

        // Regression #12: KiCad `ngbehavior` compatibility mode
        // mapping from `.kicad_pro` `/schematic/ngspice/model_mode` for modes 0..=5 + missing key.
        assert_eq!(NgspiceCompatMode::from_project_json(r#"{"schematic":{"ngspice":{"model_mode":0}}}"#).cli_args(), &["-n"]);
        assert_eq!(NgspiceCompatMode::from_project_json(r#"{"schematic":{"ngspice":{"model_mode":1}}}"#).cli_args(), &["-n"]);
        assert_eq!(NgspiceCompatMode::from_project_json(r#"{"schematic":{"ngspice":{"model_mode":2}}}"#).cli_args(), &["-n", "-D", "ngbehavior=psa"]);
        assert_eq!(NgspiceCompatMode::from_project_json(r#"{"schematic":{"ngspice":{"model_mode":3}}}"#).cli_args(), &["-n", "-D", "ngbehavior=lta"]);
        assert_eq!(NgspiceCompatMode::from_project_json(r#"{"schematic":{"ngspice":{"model_mode":4}}}"#).cli_args(), &["-n", "-D", "ngbehavior=ltpsa"]);
        assert_eq!(NgspiceCompatMode::from_project_json(r#"{"schematic":{"ngspice":{"model_mode":5}}}"#).cli_args(), &["-n", "-D", "ngbehavior=hsa"]);
        assert_eq!(NgspiceCompatMode::from_project_json(r#"{"schematic":{}}"#).cli_args(), &["-n", "-D", "ngbehavior=ltpsa"]);

        if find_ngspice().is_ok() {
            // Live ngspice test for `ngbehavior=ltpsa`: PSpice/LTspice `if(...)` parameter fails
            // under pure ngspice (`-n`) and succeeds under `LtPspice` (`-n -D ngbehavior=ltpsa`).
            let if_deck = "CompatIf\n.param gain=if(1, 2, 1)\nV1 in 0 {gain}\nR1 in 0 1k\n.tran 1u 2u\n.print tran v(in)\n.end\n";
            let pure = run_ngspice_cancellable_with_compat(if_deck, None, NgspiceCompatMode::Ngspice, None);
            assert!(
                pure.result.is_err() || pure.result.as_ref().is_ok_and(|r| r.waveforms.is_empty()),
                "if(...) should fail under pure ngspice (-n)"
            );
            let ltpsa = run_ngspice_cancellable_with_compat(if_deck, None, NgspiceCompatMode::LtPspice, None);
            let ltpsa_res = ltpsa.result.expect("if(...) must succeed under ltpsa");
            assert_eq!(ltpsa_res.waveforms.len(), 1);
            assert!((ltpsa_res.waveforms[0].y[0] - 2.0).abs() < 1e-3);

            // Regression #13: rebuilding previews from unmodified `raw_deck`
            // prevents `.option temp=127` in workbook A from leaking into workbook B (2.5 V vs
            // 1.666667 V) or duplicating on `A -> AC -> TRAN`.
            let raw_temp = "TempDiv\nV1 in 0 5 AC 1\nR1 in out 1k tc=0.01\nR2 out 0 1k\n.end\n";
            let wbk_temp_a = r#"{
  "version": 8,
  "tabs": [{
    "analysis": "TRAN",
    "commands": [".tran 1n 2u\n.option temp=127"],
    "traces": [{ "trace_type": 257, "signal": "V(out)", "color": "rgb(255, 0, 0)" }],
    "dottedSecondary": true
  }]
}"#;
            let wbk_temp_b = r#"{
  "version": 8,
  "tabs": [{
    "analysis": "TRAN",
    "commands": [".tran 1u 10u"],
    "traces": [{ "trace_type": 257, "signal": "V(out)", "color": "rgb(0, 255, 0)" }],
    "dottedSecondary": true
  }]
}"#;
            let mut temp_sim = SpiceSimState::default();
            temp_sim.load_workbook_json(wbk_temp_a).unwrap();
            temp_sim.load_schematic_deck(PathBuf::from("/tmp/temp_div.kicad_sch"), raw_temp.into());
            let res_a = run_ngspice(&temp_sim.effective_deck()).expect("run A with temp=127");
            assert!((res_a.waveforms[0].y[0] - (5.0 / 3.0)).abs() < 1e-2, "expected ~1.667 V at 127 C");
            // A -> AC -> TRAN must keep `.option temp=127` exactly once.
            temp_sim.set_analysis(SpiceAnalysis::AcSweep);
            temp_sim.set_analysis(SpiceAnalysis::Transient);
            assert_eq!(
                temp_sim.effective_deck().matches(".option temp=127").count(),
                1,
                "A -> AC -> TRAN must not duplicate .option temp=127"
            );
            // Opening B rebuilds from `raw_deck` -> no `.option temp=127` -> 2.5 V.
            temp_sim.load_workbook_json(wbk_temp_b).unwrap();
            let eff_b = temp_sim.effective_deck();
            assert!(!eff_b.contains("temp=127"), "workbook A .option leaked into B: {eff_b}");
            let res_b = run_ngspice(&eff_b).expect("run B preview without temp=127");
            assert!((res_b.waveforms[0].y[0] - 2.5).abs() < 1e-2, "expected 2.5 V at 27 C, got {}", res_b.waveforms[0].y[0]);
        }

        if find_ngspice().is_ok() {
            // Regression #10: Show Netlist (`effective_deck()`) after
            // Open TRAN -> Run -> AC -> TRAN must NOT retain stale `.print ac` cards.
            let mut nl_preview_sim = SpiceSimState::default();
            nl_preview_sim.load_workbook_json(tran_wbk).unwrap();
            let raw_ac_src = "Preview\nV1 out 0 5 AC 1\nR1 out 0 1k\n.end\n";
            let (_, base_deck) = prepare_run_deck(
                raw_ac_src,
                nl_preview_sim.analysis_overridden.then_some(nl_preview_sim.analysis),
                nl_preview_sim.analysis,
                nl_preview_sim.workbook_directive.as_deref(),
                &nl_preview_sim.workbook_extra_directives,
            );
            nl_preview_sim.deck = base_deck;
            nl_preview_sim.set_analysis(SpiceAnalysis::AcSweep);
            nl_preview_sim.set_analysis(SpiceAnalysis::Transient);
            let eff = nl_preview_sim.effective_deck();
            assert!(
                !eff.to_ascii_lowercase().contains(".print ac"),
                "stale .print ac leaked into effective_deck: {eff}"
            );
            assert!(eff.contains(".tran 1n 2u"));
            let eff_res = run_ngspice(&eff).expect("effective_deck after Run -> AC -> TRAN must run cleanly");
            assert!(!eff_res.waveforms.is_empty());
        }

        // Trailing newline preservation (e.g. ibis.wbk).
        let trailing_nl_wbk = r#"{
  "version": 8,
  "tabs": [
    {
      "analysis": "TRAN",
      "commands": [".tran 1n 2u\n"],
      "traces": [{ "trace_type": 257, "signal": "V(in)", "color": "rgb(255, 0, 0)" }],
      "dottedSecondary": false
    }
  ]
}"#;
        let mut nl_sim = SpiceSimState::default();
        nl_sim.load_workbook_json(trailing_nl_wbk).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&nl_sim.save_workbook_json()).unwrap(),
            serde_json::from_str::<serde_json::Value>(trailing_nl_wbk).unwrap()
        );

        if find_ngspice().is_ok() {
            // Regression #1: Open `.tran 1n 2u` on a fresh
            // simulator (empty deck) -> immediate Save keeps `.tran 1n 2u` -> Run via
            // `prepare_run_deck` (the exact helper `run_spice_simulation` calls) -> Rerun both
            // keep 2 us stop time throughout.
            let mut fresh_sim = SpiceSimState::default();
            fresh_sim
                .load_workbook_json(kicad_multi_wbk)
                .expect("open on fresh simulator");
            let saved_empty_deck = fresh_sim.save_workbook_json();
            assert!(
                saved_empty_deck.contains(".tran 1n 2u"),
                "immediate save on empty deck lost custom directive: {saved_empty_deck}"
            );
            let raw_netlist = "Amp\nV1 in 0 5\nR1 in 0 1k\n.end\n";
            for _run in 0..2 {
                let (mode, prepared) = prepare_run_deck(
                    raw_netlist,
                    fresh_sim.analysis_overridden.then_some(fresh_sim.analysis),
                    fresh_sim.analysis,
                    fresh_sim.workbook_directive.as_deref(),
                    &fresh_sim.workbook_extra_directives,
                );
                fresh_sim.analysis = mode;
                fresh_sim.deck = prepared;
                assert!(fresh_sim.deck.contains(".tran 1n 2u"));
                let run_res = run_ngspice(&fresh_sim.effective_deck()).expect("ngspice .tran 1n 2u");
                assert!(!run_res.waveforms.is_empty());
                let max_t = *run_res.waveforms[0].x.last().unwrap();
                assert!((max_t - 2e-6).abs() < 1e-7, "expected ~2 us stop time, got {max_t}");
                fresh_sim.set_run_result(Ok(run_res));
            }
            // Regression #5: unsupported KiCad trace `P(R1)`
            // alongside valid `V(in)` does not blank `V(in)` (separate `.print` lines), and
            // Save after Run preserves both `V(in)` and unplotted `P(R1)` verbatim.
            let ml_outcome = run_ngspice_cancellable(&ml_sim.effective_deck(), None, None);
            let ml_res = ml_outcome.result.expect("ngspice with V(in) + P(R1)");
            assert_eq!(ml_res.waveforms.len(), 1, "V(in) must still plot despite bad P(R1)");
            assert!(ml_res.waveforms[0].name.eq_ignore_ascii_case("v(in)"));
            ml_sim.set_run_outcome(SpiceRunOutcome {
                result: Ok(ml_res),
                combined_log: ml_outcome.combined_log,
                warning: ml_outcome.warning,
                cancelled: ml_outcome.cancelled,
            });
            let saved_ml_after_run: serde_json::Value =
                serde_json::from_str(&ml_sim.save_workbook_json()).unwrap();
            assert_eq!(
                saved_ml_after_run, orig_ml_val,
                "Save after Run must keep unplotted KiCad trace P(R1) and multiline command"
            );
            // Hiding V(in) removes V(in) on Save while still keeping unplotted P(R1).
            ml_sim.result.as_mut().unwrap().waveforms[0].visible = false;
            let saved_ml_hidden: serde_json::Value =
                serde_json::from_str(&ml_sim.save_workbook_json()).unwrap();
            let hidden_traces = saved_ml_hidden["tabs"][0]["traces"].as_array().unwrap();
            assert_eq!(hidden_traces.len(), 1);
            assert_eq!(hidden_traces[0]["signal"], "P(R1)");

            // Regression #8: `.save all` from workbook `commands` reaches
            // the ngspice run deck so calculated traces like `V(/q1)+2*V(/q2)+12` plot cleanly.
            let calc_wbk = r#"{
  "version": 8,
  "tabs": [
    {
      "analysis": "TRAN",
      "commands": [".tran 1u 2u", ".kicad adjustpaths", ".save all"],
      "traces": [
        { "trace_type": 257, "signal": "V(/q1)+2*V(/q2)+12", "color": "rgb(255, 0, 0)" }
      ],
      "dottedSecondary": true
    }
  ]
}"#;
            let mut calc_sim = SpiceSimState::default();
            calc_sim.load_workbook_json(calc_wbk).unwrap();
            let raw_calc = "Calc\nV1 /q1 0 1\nR1 /q1 0 1k\nV2 /q2 0 2\nR2 /q2 0 1k\n.end\n";
            let (_, calc_base) = prepare_run_deck(
                raw_calc,
                calc_sim.analysis_overridden.then_some(calc_sim.analysis),
                calc_sim.analysis,
                calc_sim.workbook_directive.as_deref(),
                &calc_sim.workbook_extra_directives,
            );
            assert!(calc_base.contains(".save all\n"));
            assert!(!calc_base.contains(".kicad adjustpaths"));
            calc_sim.deck = calc_base;
            let calc_res = run_ngspice(&calc_sim.effective_deck()).expect("ngspice calculated trace");
            assert_eq!(calc_res.waveforms.len(), 1);
            assert!((calc_res.waveforms[0].y[0] - 17.0).abs() < 1e-3);
            calc_sim.set_run_result(Ok(calc_res));
            assert_eq!(
                serde_json::from_str::<serde_json::Value>(&calc_sim.save_workbook_json()).unwrap(),
                serde_json::from_str::<serde_json::Value>(calc_wbk).unwrap()
            );

            // Regression #2: Run A -> Open B with different traces -> immediate
            // Save preserves B's traces instead of A's stale waveforms.
            let wbk_b = r#"{
  "version": 8,
  "tabs": [
    {
      "analysis": "TRAN",
      "commands": [".tran 1u 5u"],
      "traces": [
        { "trace_type": 257, "signal": "V(other)", "color": "rgb(0, 128, 255)", "view": 0 }
      ],
      "dottedSecondary": true
    }
  ]
}"#;
            fresh_sim.load_workbook_json(wbk_b).expect("open workbook B");
            assert!(fresh_sim.result.is_none(), "stale result A must be cleared on Open B");
            let saved_b = fresh_sim.save_workbook_json();
            let val_b: serde_json::Value = serde_json::from_str(&saved_b).unwrap();
            assert_eq!(val_b["tabs"][0]["traces"][0]["signal"], "V(other)");
            assert_eq!(val_b["tabs"][0]["traces"][0]["color"], "rgb(0, 128, 255)");
        }
    }

    #[test]
    fn spice_multipin_currents_follow_model_terminals() {
        let deck = "Multi\nV1 v 0 5\nV2 b 0 .6\nQ1 v b 0 N\n.model N NPN\nM1 v b 0 0 MOS\n.model MOS NMOS\n.subckt divider in out g\nR1 in out 1k\nR2 out g 1k\n.ends\nXU1 v a 0 divider\n.dc V1 4 5 1\n.end\n";
        let mut sim = SpiceSimState::default();
        for (reference, number, map, expected) in [
            ("Q1", "3", "1=E 2=B 3=C", "I(Q1:c)"),
            ("M1", "2", "1=G 2=D 3=S", "I(M1:d)"),
            ("U1", "5", "5=in 6=out 7=g", "I(XU1:in)"),
        ] {
            assert_eq!(current_probe_for_pin(deck, reference, number, map).unwrap(), expected);
            let pending = current_probe_for_pin("", reference, number, map).unwrap();
            assert!(sim.add_probe_signal(&pending).unwrap());
        }
        assert!(current_probe_for_pin(deck, "U1", "2", "1=in 3=g").is_err());
        assert!(current_probe_for_pin(deck, "Q1", "1", "1=C 1=B").is_err());
        let printed = apply_tuner_and_probes_with_pending(deck, SpiceAnalysis::DcSweep, &[],
            &sim.custom_probes(), &[], &sim.pending_current_probes());
        sim.deck = deck.into();
        sim.canonicalize_probes_against_deck();
        assert_eq!(sim.custom_probes(), ["I(Q1:c)", "I(M1:d)", "I(XU1:in)"]);
        assert_eq!(printed.matches(".probe alli").count(), 1);
        if find_ngspice().is_ok() {
            let result = run_ngspice(&printed).unwrap();
            assert_eq!(result.waveforms.len(), 3, "{printed}");
            let input = result.waveforms.iter().find(|w| w.name.eq_ignore_ascii_case("I(XU1:in)")).unwrap();
            assert!((input.y[0] - 0.002).abs() < 1e-8);
            assert!((input.y[1] - 0.0025).abs() < 1e-8);
        }
    }

    #[test]
    fn spice_probe_and_tune_helpers_format_validate_and_deduplicate() {
        assert_eq!(format_spice_voltage_probe("/out").unwrap(), "V(/out)");
        assert_eq!(format_spice_voltage_probe("  Net 1 ").unwrap(), "V(Net_1)");
        assert_eq!(format_spice_voltage_probe("/D[0]").unwrap(), "V(/D_0_)");
        assert_eq!(format_spice_voltage_probe("/V_{OUT}").unwrap(), "V(/VOUT)");
        assert_eq!(format_spice_voltage_probe("/~{RST}").unwrap(), "V(/_RST)");
        assert_eq!(format_spice_voltage_probe("//foo").unwrap(), "V(/root/foo)");
        assert_eq!(convert_to_spice_markup("/CH/GND"), "GND");
        assert!(format_spice_voltage_probe("/CH/GND").is_err(), "ground reference refused");
        assert!(format_spice_voltage_probe("0").is_err(), "ground 0 refused");
        assert_eq!(format_spice_voltage_probe("//GND").unwrap(), "V(/root/GND)");
        assert_eq!(format_spice_voltage_probe("/VPP{slash}MCLR").unwrap(), "V(/VPP/MCLR)");
        assert_eq!(format_spice_voltage_probe("/A{slash}GND").unwrap(), "V(/A/GND)");
        assert_eq!(format_spice_voltage_probe("/GND{slash}GND").unwrap(), "V(/GND/GND)");
        assert_eq!(format_spice_voltage_probe("/{slash}foo").unwrap(), "V(/root/foo)");
        assert_eq!(format_spice_voltage_probe("Net-(U1-+)").unwrap(), "V(Net-_U1-+_)");
        assert_eq!(format_spice_voltage_probe("Net-(U1--)").unwrap(), "V(Net-_U1--_)");
        assert!(format_spice_voltage_probe("   ").is_err());

        // Clicking R1/R3/C1 in Tune mode records them in `selected_tuners` without touching
        // `tuner_overrides`, both before first Run (including `${SIM.PARAMS}` / `R` values)
        // and after deck load (so subsequent schematic nominal edits are never overwritten).
        let mut pre_run = SpiceSimState::default();
        assert!(pre_run.add_tuner_for_symbol("R101", "${SIM.PARAMS}").unwrap());
        assert!(pre_run.add_tuner_for_symbol("R1", "1M").unwrap());
        assert!(pre_run.tuner_overrides().is_empty());
        assert_eq!(pre_run.selected_tuners(), vec!["R101".to_string(), "R1".to_string()]);

        let mut deck_sim = SpiceSimState::default();
        deck_sim.deck = "Div\nV1 in 0 10\nR1 in out 1Meg\nR2 out 0 1Meg\nR3 out 0 4.7k\nC1 out 0 100u\n.dc V1 10 10 1\n.end\n".into();
        assert!(deck_sim.add_tuner_for_symbol("R1", "1M").unwrap());
        assert!(!deck_sim.add_tuner_for_symbol("r1", "1M").unwrap());
        assert!(deck_sim.add_tuner_for_symbol("R3", "4k7").unwrap());
        assert!(deck_sim.add_tuner_for_symbol("C1", "100µF").unwrap());
        assert!(deck_sim.add_tuner_for_symbol("R99", "1k").is_err(), "missing from deck refused");
        assert!(deck_sim.tuner_overrides().is_empty(), "clicking never mutates tuner_overrides");

        // Deck-aware current probe resolution: LED1 -> I(DLED1), D1 -> XD1 needs a terminal,
        // ambiguous XD1 + RD1 refused instead of probing RD1, and .subckt internals ignored.
        let bridge_deck = "Pwr\n.subckt bridge a b c d\nR1 a b 1k\n.ends\nXD1 in 0 out 0 bridge\nDLED1 out 0 DMOD\n.end\n";
        assert_eq!(resolve_current_probe_in_deck(bridge_deck, "LED1").unwrap(), "I(DLED1)");
        assert!(resolve_current_probe_in_deck(bridge_deck, "D1").is_err(), "XD1 requires a pin");
        assert!(resolve_current_probe_in_deck(bridge_deck, "R1").is_err(), ".subckt R1 ignored");
        let ambig_deck = "Ambig\nXD1 in 0 out 0 bridge\nRD1 in 0 10k\n.end\n";
        assert!(resolve_current_probe_in_deck(ambig_deck, "D1").is_err(), "XD1 + RD1 ambiguous");

        assert_eq!(format_spice_current_probe("R1").unwrap(), "I(R1)");
        assert_eq!(format_spice_current_probe("V1").unwrap(), "I(V1)");
        assert!(format_spice_current_probe("Q1").is_err(), "a transistor requires a pin");
        assert!(format_spice_current_probe("M1").is_err(), "a transistor requires a pin");
        assert!(format_spice_current_probe("R?").is_err());
        assert!(format_spice_current_probe("#PWR01").is_err());
        assert!(format_spice_current_probe("").is_err());

        // Resistor current probe `I(R1)` injects `.probe alli` once without duplicating an
        // existing workbook `.probe alli`, and simulates cleanly in ngspice when available.
        let dc_deck = "Series\nV1 in 0 4\nR1 in mid 1k\nR2 mid 0 1k\n.dc V1 4 5 1\n.end\n";
        let with_probe = apply_tuner_and_probes(dc_deck, SpiceAnalysis::DcSweep, &[], &["I(R1)".into()]);
        assert_eq!(with_probe.matches(".probe alli").count(), 1);
        let already_probed = "Series\nV1 in 0 4\nR1 in mid 1k\nR2 mid 0 1k\n.probe alli\n.dc V1 4 5 1\n.end\n";
        let no_dup = apply_tuner_and_probes(already_probed, SpiceAnalysis::DcSweep, &[], &["I(R1)".into()]);
        assert_eq!(no_dup.matches(".probe alli").count(), 1);
        if find_ngspice().is_ok() {
            let res = run_ngspice(&with_probe).expect("ngspice I(R1) DC sweep");
            assert_eq!(res.waveforms.len(), 1);
            assert!((res.waveforms[0].y[0] - 0.002).abs() < 1e-6);
            assert!((res.waveforms[0].y[1] - 0.0025).abs() < 1e-6);
        }

        let mut sim = SpiceSimState::default();
        assert!(sim.add_probe_signal("V(/out)").unwrap());
        assert!(!sim.add_probe_signal("v(/out)").unwrap(), "case-insensitive dedup");
        assert!(sim.add_probe_signal("I(R1)").unwrap());
        assert_eq!(sim.custom_probes(), vec!["V(/out)".to_string(), "I(R1)".to_string()]);
        assert!(sim.ui.borrow().show_probes);
        assert!(sim.ui.borrow().show_side_panel);

        assert!(sim.add_tuner_for_symbol("R1", "10k").unwrap());
        assert!(!sim.add_tuner_for_symbol("r1", "10k").unwrap(), "case-insensitive dedup");
        assert!(sim.add_tuner_for_symbol("C2", "100n").unwrap());
        assert!(sim.add_tuner_for_symbol("L1", "4.7u").unwrap());
        assert!(sim.add_tuner_for_symbol("U1", "LM358").is_err());
        assert!(sim.add_tuner_for_symbol("R?", "10k").is_err());
        assert!(sim.add_tuner_for_symbol("#PWR01", "GND").is_err());
        assert_eq!(sim.selected_tuners().len(), 3);
        assert!(sim.tuner_overrides().is_empty());
        assert!(sim.ui.borrow().show_tuner);
    }

    #[test]
    fn spice_dual_axis_and_deferred_probe_canonicalization() {
        // 1. Mixed V + A plot: 0..5 V ramp + 200..0 uA descending
        //    ramp must activate the secondary right-hand current axis so current is not crushed
        //    against the 0 V line, and both axes must scale together under Y zoom.
        let v_wf = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "time".into(),
            x: vec![0.0, 0.25, 0.5, 0.75, 1.0],
            y: vec![0.0, 1.25, 2.5, 3.75, 5.0],
            phase_deg: Vec::new(),
            visible: true,
            color: 0x76e0c3,
        };
        let i_wf = SpiceWaveform {
            name: "i(r1)".into(),
            x_label: "time".into(),
            x: vec![0.0, 0.25, 0.5, 0.75, 1.0],
            y: vec![200e-6, 150e-6, 100e-6, 50e-6, 0.0],
            phase_deg: Vec::new(),
            visible: true,
            color: 0x60a5fa,
        };
        let mixed = vec![v_wf.clone(), i_wf.clone()];
        let frame = PlotFrame::compute_xy(&mixed, 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 100.0, 100.0)
            .expect("mixed V+A frame");
        assert!(frame.has_current_axis, "mixed V+A must enable secondary current axis");
        // At x = 25%: v(out) = 1.25 V -> 75% down (y_px = 75); i(r1) = 150 uA -> 25% down (y_px = 25).
        assert!((frame.y_to_px_for(1.25, false) - 75.0).abs() < 1e-6);
        assert!((frame.y_to_px_for(150e-6, true) - 25.0).abs() < 1e-6);

        // Y zoom [0.25, 0.75] zooms both left voltage and right current ranges around their midpoints.
        let zoomed = PlotFrame::compute_xy(&mixed, 0.0, 1.0, 0.25, 0.75, 0.0, 0.0, 100.0, 100.0)
            .expect("zoomed mixed frame");
        assert!(zoomed.has_current_axis);
        assert!((zoomed.min_y - 1.25).abs() < 1e-6 && (zoomed.max_y - 3.75).abs() < 1e-6);
        assert!((zoomed.min_i - 50e-6).abs() < 1e-9 && (zoomed.max_i - 150e-6).abs() < 1e-9);

        // Range summary includes right-hand current range, and PNG export succeeds cleanly.
        let summary = waveform_range_summary_xy(&mixed, true, 0.0, 1.0, 0.0, 1.0)
            .expect("mixed V+A summary");
        assert!(summary.contains("I (right):"), "summary should note right current axis: {summary}");
        let png = render_spice_plot_png(&mixed, true, true, false, true, 0.0, 1.0, None, 640, 320)
            .expect("mixed V+A PNG");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Pure current plot uses the primary left axis (no duplicate right axis).
        let i_only = PlotFrame::compute_xy(&[i_wf.clone()], 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 100.0, 100.0)
            .expect("current-only frame");
        assert!(!i_only.has_current_axis);

        // AC Bode plot (even with phase hidden) shares the dB magnitude axis.
        let ac_v = SpiceWaveform {
            name: "v(out)".into(),
            x_label: "frequency".into(),
            x: vec![10.0, 100.0, 1000.0],
            y: vec![0.0, -3.0, -20.0],
            phase_deg: vec![0.0, -45.0, -84.0],
            visible: true,
            color: 0x76e0c3,
        };
        let ac_i = SpiceWaveform {
            name: "i(r1)".into(),
            x_label: "frequency".into(),
            x: vec![10.0, 100.0, 1000.0],
            y: vec![-60.0, -63.0, -80.0],
            phase_deg: vec![0.0, -45.0, -84.0],
            visible: true,
            color: 0x60a5fa,
        };
        let ac_frame = PlotFrame::compute_xy(&[ac_v, ac_i], 0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 100.0, 100.0)
            .expect("AC Bode frame");
        assert!(!ac_frame.has_current_axis, "AC Bode shares dB axis");

        // 2. Deferred pre-Run current probe canonicalization:
        //    Shift+P LED1 before Run -> load_schematic_deck -> canonicalizes to I(DLED1) ->
        //    picking LED1 again dedups -> hiding i(dled1) -> Save -> Open has 0 stale I(LED1).
        let mut sim = SpiceSimState::default();
        assert!(sim.add_probe_signal("I(LED1)").unwrap());
        assert_eq!(sim.custom_probes(), vec!["I(LED1)".to_string()]);
        let led_deck = "Led\nV1 in 0 5\nR1 in a 1k\nDLED1 a 0 DMOD\n.model DMOD D\n.dc V1 0 5 1\n.end\n";
        sim.load_schematic_deck(PathBuf::from("led.kicad_sch"), led_deck.into());
        assert_eq!(
            sim.custom_probes(),
            vec!["I(DLED1)".to_string()],
            "load_schematic_deck must canonicalize pre-Run I(LED1) to I(DLED1)"
        );
        let resolved_second = resolve_current_probe_in_deck(&sim.deck, "LED1").unwrap();
        assert_eq!(resolved_second, "I(DLED1)");
        assert!(
            !sim.add_probe_signal(&resolved_second).unwrap(),
            "second click on LED1 after Run must deduplicate against canonical I(DLED1)"
        );
        // Simulate Run returning i(dled1), then hide it and save workbook: no stale I(LED1) saved.
        sim.set_run_result(Ok(SpiceRunResult {
            waveforms: vec![SpiceWaveform {
                name: "i(dled1)".into(),
                x_label: "v-sweep".into(),
                x: vec![0.0, 5.0],
                y: vec![0.0, 4e-3],
                phase_deg: Vec::new(),
                visible: false,
                color: 0x76e0c3,
            }],
            op_values: Vec::new(),
            raw_log: String::new(),
        }));
        let saved_wbk = sim.save_workbook_json();
        assert!(
            !saved_wbk.contains("LED1"),
            "hidden canonicalized probe must not re-save as stale I(LED1): {saved_wbk}"
        );

        // 3. Pre-Run subcircuit current probe `I(D1)` against `XD1` is dropped and its refusal
        //    warning is surfaced even after ngspice finishes running default curves.
        let mut sub_sim = SpiceSimState::default();
        assert!(sub_sim.add_probe_signal("I(D1)").unwrap());
        let sub_deck = "Sub\n.subckt bridge a b c d\nR1 a b 1k\n.ends\nV1 in 0 5\nXD1 in 0 out 0 bridge\n.dc V1 0 5 1\n.end\n";
        sub_sim.load_schematic_deck(PathBuf::from("sub.kicad_sch"), sub_deck.into());
        assert!(sub_sim.custom_probes().is_empty(), "invalid XD1 probe dropped");
        assert!(
            sub_sim.warning.as_deref().is_some_and(|w| w.contains("XD1")),
            "refusal warning must be set on load: {:?}",
            sub_sim.warning
        );
        sub_sim.set_run_outcome(SpiceRunOutcome {
            result: Ok(SpiceRunResult {
                waveforms: vec![v_wf.clone()],
                op_values: Vec::new(),
                raw_log: String::new(),
            }),
            combined_log: String::new(),
            warning: None,
            cancelled: false,
        });
        assert!(
            sub_sim.warning.as_deref().is_some_and(|w| w.contains("XD1")),
            "refusal warning must survive set_run_outcome: {:?}",
            sub_sim.warning
        );

        // 4. Removing sole pre-Run probe leaves custom_probes empty and workbook with no signals.
        let mut rm_sim = SpiceSimState::default();
        assert!(rm_sim.add_probe_signal("I(R1)").unwrap());
        rm_sim.ui.borrow_mut().custom_probes.retain(|p| !p.eq_ignore_ascii_case("I(R1)"));
        assert!(rm_sim.custom_probes().is_empty());
        let empty_wbk = rm_sim.save_workbook_json();
        assert!(!empty_wbk.contains("I(R1)"), "removed sole probe must not remain in workbook");

        // 5. Real `pane.rs` Run completion path: assigns
        //    `raw_deck` + `deck` directly and calls `set_run_outcome` WITHOUT calling
        //    `load_schematic_deck`. Pre-Run `I(LED1)` canonicalizes to `I(DLED1)` before
        //    `effective_deck()`, pre-Run `I(D1)` against `XD1` drops with a refusal warning
        //    (cleared on the next Run), and loaded workbook `I(Q1:c)` is never dropped.
        let mut run_led = SpiceSimState::default();
        assert!(run_led.add_probe_signal("I(LED1)").unwrap());
        run_led.raw_deck = led_deck.into();
        run_led.deck = led_deck.into();
        run_led.set_run_outcome(SpiceRunOutcome {
            result: Ok(SpiceRunResult {
                waveforms: vec![SpiceWaveform {
                    name: "i(dled1)".into(),
                    x_label: "v-sweep".into(),
                    x: vec![0.0, 5.0],
                    y: vec![0.0, 4e-3],
                    phase_deg: Vec::new(),
                    visible: false,
                    color: 0x76e0c3,
                }],
                op_values: Vec::new(),
                raw_log: String::new(),
            }),
            combined_log: String::new(),
            warning: None,
            cancelled: false,
        });
        assert_eq!(run_led.custom_probes(), vec!["I(DLED1)".to_string()]);
        assert!(!run_led.add_probe_signal("I(DLED1)").unwrap(), "second click deduplicates");
        assert!(!run_led.save_workbook_json().contains("LED1"), "hidden LED1 not re-saved");

        let mut run_xd = SpiceSimState::default();
        assert!(run_xd.add_probe_signal("I(D1)").unwrap());
        run_xd.raw_deck = sub_deck.into();
        run_xd.deck = sub_deck.into();
        run_xd.set_run_outcome(SpiceRunOutcome {
            result: Ok(SpiceRunResult {
                waveforms: vec![v_wf.clone()],
                op_values: Vec::new(),
                raw_log: String::new(),
            }),
            combined_log: String::new(),
            warning: None,
            cancelled: false,
        });
        assert!(run_xd.custom_probes().is_empty(), "XD1 dropped in set_run_outcome");
        assert!(
            run_xd.warning.as_deref().is_some_and(|w| w.contains("XD1")),
            "XD1 refusal warning surfaced in set_run_outcome: {:?}",
            run_xd.warning
        );
        // Subsequent Run clears the one-shot probe warning.
        run_xd.set_run_outcome(SpiceRunOutcome {
            result: Ok(SpiceRunResult {
                waveforms: vec![v_wf.clone()],
                op_values: Vec::new(),
                raw_log: String::new(),
            }),
            combined_log: String::new(),
            warning: None,
            cancelled: false,
        });
        assert!(run_xd.warning.is_none(), "next Run clears stale probe_warning");

        // Loaded workbook current `I(Q1:c)` (not picked pre-Run) is preserved untouched.
        let mut wbk_sim = SpiceSimState::default();
        wbk_sim.ui.borrow_mut().custom_probes.push("I(Q1:c)".into());
        wbk_sim.raw_deck = led_deck.into();
        wbk_sim.deck = led_deck.into();
        wbk_sim.set_run_outcome(SpiceRunOutcome {
            result: Ok(SpiceRunResult {
                waveforms: vec![v_wf],
                op_values: Vec::new(),
                raw_log: String::new(),
            }),
            combined_log: String::new(),
            warning: None,
            cancelled: false,
        });
        assert_eq!(wbk_sim.custom_probes(), vec!["I(Q1:c)".to_string()]);
        assert!(wbk_sim.save_workbook_json().contains("I(Q1:c)"));

        // 6. Missing workbook `I(V1)` beside unrelated `RV1` is never prefix-retargeted
        //   , while pending pre-Run `I(LED1)` remaps to `I(DLED1)`.
        let rv_deck = "Pot\nV2 in 0 5\nRV1 in 0 10k\n.dc V2 0 5 1\n.end\n";
        let wbk_deck = apply_tuner_and_probes_with_user_signals(
            rv_deck,
            SpiceAnalysis::DcSweep,
            &[],
            &["I(V1)".into()],
            &[],
        );
        assert!(wbk_deck.contains("I(V1)") && !wbk_deck.contains("RV1)\n") && !wbk_deck.contains("I(RV1)"));
        let pending_deck = apply_tuner_and_probes_with_pending(
            led_deck,
            SpiceAnalysis::DcSweep,
            &[],
            &["I(LED1)".into()],
            &[],
            &["I(LED1)".into()],
        );
        assert!(pending_deck.contains(".print dc I(DLED1)"));

        // 7. Sole pre-Run `I(D1)` -> `XD1` on a deck with no default `.print`: `set_run_outcome`
        //    `Err` surfaces the XD1 refusal inside `self.error`.
        let mut err_xd = SpiceSimState::default();
        assert!(err_xd.add_probe_signal("I(D1)").unwrap());
        err_xd.raw_deck = sub_deck.into();
        err_xd.deck = sub_deck.into();
        err_xd.set_run_outcome(SpiceRunOutcome {
            result: Err("no simulations run!".into()),
            combined_log: String::new(),
            warning: None,
            cancelled: false,
        });
        assert!(
            err_xd.error.as_deref().is_some_and(|e| e.contains("XD1") && e.contains("no simulations run!")),
            "Err outcome must include dropped pending probe refusal: {:?}",
            err_xd.error
        );

        // 8. Densely sampled flat dashed trace: 10,008 samples
        //    over 700 px with 6 on / 4 off emits exactly 70 continuous dash subpaths (not 6,074).
        let n_samples = 10_008usize;
        let mut dash_phase = 0.0;
        let mut last_end: Option<(f32, f32)> = None;
        let mut moves = 0usize;
        let mut ink_px = 0.0f64;
        for i in 1..n_samples {
            let x0 = (i - 1) as f64 / (n_samples - 1) as f64 * 700.0;
            let x1 = i as f64 / (n_samples - 1) as f64 * 700.0;
            dash_segment_pixels(x0, 50.0, x1, 50.0, 6.0, 4.0, &mut dash_phase, |ax, ay, bx, by| {
                ink_px += ((bx - ax).powi(2) + (by - ay).powi(2)).sqrt();
                emit_continuous_dash_segment(
                    ax,
                    ay,
                    bx,
                    by,
                    &mut last_end,
                    |is_move, _, _| {
                        if is_move {
                            moves += 1;
                        }
                    },
                );
            });
        }
        assert_eq!(moves, 70, "700 px at 6+4 dash pitch must emit 70 subpaths, not per-sample moves");
        assert!((ink_px - 420.0).abs() < 1e-6, "ink length must remain 420 px: {ink_px}");

        // 9. Stale pending probe cleared by `load_workbook_json`: picking D1
        //    before Run then opening a workbook with `I(D1)` preserves `I(D1)` across Run on XD1.
        let mut stale_sim = SpiceSimState::default();
        assert!(stale_sim.add_probe_signal("I(D1)").unwrap());
        assert_eq!(stale_sim.pending_current_probes(), vec!["I(D1)".to_string()]);
        let wbk_with_d1 = r##"{
            "version": 1,
            "tabs": [{
                "analysis": "dc",
                "commands": [".dc V1 0 5 1"],
                "traces": [{"signal": "I(D1)", "color": "#76e0c3"}]
            }]
        }"##;
        stale_sim.load_workbook_json(wbk_with_d1).expect("load workbook");
        assert!(stale_sim.pending_current_probes().is_empty(), "workbook load clears pending picks");
        stale_sim.raw_deck = sub_deck.into();
        stale_sim.deck = sub_deck.into();
        stale_sim.set_run_outcome(SpiceRunOutcome {
            result: Ok(SpiceRunResult {
                waveforms: Vec::new(),
                op_values: Vec::new(),
                raw_log: String::new(),
            }),
            combined_log: String::new(),
            warning: None,
            cancelled: false,
        });
        assert_eq!(stale_sim.custom_probes(), vec!["I(D1)".to_string()]);
        assert!(stale_sim.save_workbook_json().contains("I(D1)"));
    }

    #[test]
    fn update_pcb_dialog_summary_notes_second_undo_step_only_when_block_layouts_will_apply() {
        let mut dlg = UpdatePcbDialogState::default();
        dlg.lines.push(UpdateLine {
            kind: UpdateKind::Change,
            reference: "R1".into(),
            value: "10k".into(),
            footprint: String::new(),
            detail: "updated".into(),
        });

        // Box off (default): single undo step.
        dlg.options.transfer_groups = true;
        dlg.options.apply_design_block_layouts = false;
        dlg.has_new_linked_groups = true;
        assert_eq!(dlg.summary(), "1 changed. One step to undo.");

        // Box on + new linked groups present: mentions second undo step.
        dlg.options.apply_design_block_layouts = true;
        assert_eq!(
            dlg.summary(),
            "1 changed. One step to undo, block layouts are a second step."
        );

        // Box on, but transfer_groups off: single undo step.
        dlg.options.transfer_groups = false;
        assert_eq!(dlg.summary(), "1 changed. One step to undo.");

        // Box on + transfer_groups on, but plan has no new linked groups: single undo step.
        dlg.options.transfer_groups = true;
        dlg.has_new_linked_groups = false;
        assert_eq!(dlg.summary(), "1 changed. One step to undo.");

        // Import Netlist mode: single undo step even when flags and has_new_linked_groups are set.
        dlg.has_new_linked_groups = true;
        dlg.netlist_path = Some(PathBuf::from("demo.net"));
        assert_eq!(dlg.summary(), "1 changed. One step to undo.");
    }

    #[test]
    fn smith_math_matches_kicad_174_formulas_and_singularities() {
        // Port parsing & reflection vs transmission filter
        assert_eq!(parse_sparam_ports("S_1_1"), Some((1, 1)));
        assert_eq!(parse_sparam_ports("s_2_1"), Some((2, 1)));
        assert_eq!(parse_sparam_ports("S_1_2_3"), None);
        assert_eq!(parse_sparam_ports("V(out)"), None);
        assert!(is_smith_reflection_trace("S_1_1"));
        assert!(is_smith_reflection_trace("s_2_2"));
        assert!(!is_smith_reflection_trace("S_2_1"));
        assert!(!is_smith_reflection_trace("S_1_2"));
        assert!(is_smith_reflection_trace("V(out)"));

        // Gamma -> Impedance (50 Ohm)
        let (r0, x0) = gamma_to_impedance(0.0, 0.0, 50.0).unwrap();
        assert!((r0 - 50.0).abs() < 1e-9 && x0.abs() < 1e-9);
        let (rs, xs) = gamma_to_impedance(-1.0, 0.0, 50.0).unwrap();
        assert!(rs.abs() < 1e-9 && xs.abs() < 1e-9);
        assert_eq!(gamma_to_impedance(1.0, 0.0, 50.0), None); // open-circuit singularity
        let (ri, xi) = gamma_to_impedance(0.0, 1.0, 50.0).unwrap();
        assert!(ri.abs() < 1e-9 && (xi - 50.0).abs() < 1e-9); // Z = +j50

        // VSWR & Return Loss
        assert!((smith_vswr(0.0) - 1.0).abs() < 1e-9);
        assert!((smith_vswr(0.5) - 3.0).abs() < 1e-9);
        assert!(smith_vswr(1.0).is_infinite());
        assert!(smith_vswr(1.2).is_infinite());
        assert!(smith_return_loss_db(0.0).is_infinite());
        assert!((smith_return_loss_db(0.1) - 20.0).abs() < 1e-9);
        assert!(smith_return_loss_db(1.0).abs() < 1e-9);

        // Series L / C at 1 MHz
        let l = smith_series_inductance(2.0 * std::f64::consts::PI * 1e6 * 1e-6, 1e6).unwrap();
        assert!((l - 1e-6).abs() < 1e-12);
        assert_eq!(smith_series_inductance(-10.0, 1e6), None);
        let c = smith_series_capacitance(-1.0 / (2.0 * std::f64::consts::PI * 1e6 * 1e-9), 1e6).unwrap();
        assert!((c - 1e-9).abs() < 1e-15);
        assert_eq!(smith_series_capacitance(10.0, 1e6), None);

        // SmithView screen <-> gamma round-trip and zoom_about_point invariance
        let view = SmithView::fit(20.0, 20.0, 400.0, 300.0, 1.5, 0.1, -0.2);
        let (sx, sy) = view.to_screen(0.3, -0.4);
        let (gx, gy) = view.to_gamma(sx, sy);
        assert!((gx - 0.3).abs() < 1e-9 && (gy - (-0.4)).abs() < 1e-9);
        let (nx, ny) = view.zoom_about_point(sx, sy, 3.0);
        let zoomed = SmithView::fit(20.0, 20.0, 400.0, 300.0, 3.0, nx, ny);
        let (sx2, sy2) = zoomed.to_screen(0.3, -0.4);
        assert!((sx2 - sx).abs() < 1e-6 && (sy2 - sy).abs() < 1e-6);

        // Per-port Z0 parsing: omitted z0 defaults to 50 Ohm (never borrows port 1's z0),
        // spaces around `=` and `+` continuation lines are supported.
        assert!((parse_smith_reference_impedance("* empty") - 50.0).abs() < 1e-9);
        let p_omit = parse_smith_port_impedances(
            "V1 in 0 dc 0 ac 1 portnum 1 z0 75\nV2 out 0 dc 0 ac 1 portnum 2\n.sp lin 3 1k 3k\n",
        );
        assert_eq!(p_omit.get(&1).copied(), Some(75.0));
        assert_eq!(p_omit.get(&2).copied(), Some(50.0));
        assert_eq!(smith_z0_for_trace("s_2_2", &p_omit, 50.0), 50.0);

        let p_eq = parse_smith_port_impedances(
            "V1 in 0 dc 0 ac 1 portnum = 1 z0 = 100\nV2 out 0 dc 0 ac 1 portnum 2\n+ z0 75\n",
        );
        assert_eq!(p_eq.get(&1).copied(), Some(100.0));
        assert_eq!(p_eq.get(&2).copied(), Some(75.0));

        // Parameterized z0 (`{zz}`, `{2*zz}`, spaced `.param zz = 25 + 50`, last-def-wins
        // `.param b=30 / a={b*2} / b=40`), and unresolvable `{missing}` stays `None`.
        let p_param = parse_smith_port_impedances_opt(
            ".param zz=37.5\n.param b=30\n.param a={b*2}\n.param b=40\n.param spc = 25 + 50\nV1 in 0 ac 1 portnum 1 z0 {2*zz}\nV2 out 0 ac 1 portnum 2 z0 {missing}\nV3 p3 0 ac 1 portnum 3 z0 {a}\nV4 p4 0 ac 1 portnum 4 z0 {spc}\n",
        );
        assert_eq!(p_param.get(&1).copied(), Some(Some(75.0)));
        assert_eq!(p_param.get(&2).copied(), Some(None));
        assert_eq!(p_param.get(&3).copied(), Some(Some(80.0)), "last-def-wins b=40 -> a=80");
        assert_eq!(p_param.get(&4).copied(), Some(Some(75.0)), "spaced 25 + 50 -> 75");
        assert_eq!(smith_z0_for_trace_opt("s_1_1", &p_param, 50.0), Some(75.0));
        assert_eq!(smith_z0_for_trace_opt("s_2_2", &p_param, 50.0), None);

        // Single-schematic `.sp` with continuation-wrapped mismatched `.print ac` + unresolved
        // port 3 `z0 {sqrt(5625)}` still strips `.print ac` (keeping comment) and plots s_3_3.
        let cont_sp = "test\nV1 in 0 ac 1 portnum 1 z0 50\nV2 out 0 ac 1 portnum 2 z0 75\nV3 m 0 ac 1 portnum 3 z0 {sqrt(5625)}\n.sp lin 3 1k 3k\n.print\n* keep\n+ ac v(in)\n.end\n";
        let (_, d_cont) = prepare_run_deck(cont_sp, None, SpiceAnalysis::Transient, None, &[]);
        assert!(d_cont.contains("* keep"), "{d_cont}");
        assert!(!d_cont.contains("+ ac v(in)"), "{d_cont}");
        assert!(d_cont.contains("s_3_3"), "unresolved-Z0 port 3 must still plot s_3_3: {d_cont}");

        // Suffix-prefixed arithmetic expressions (`{1k/10-25}`, `{1k*0.075}`, `{0.05k+25}`,
        // `{100m*750}`, `{75u*1Meg}`) must evaluate full arithmetic rather than stopping at the first suffix.
        for expr in ["{1k/10-25}", "{1k*0.075}", "{0.05k+25}", "{100m*750}", "{75u*1Meg}"] {
            let p_suf = parse_smith_port_impedances_opt(&format!("V2 out 0 ac 1 portnum 2 z0 {expr}\n"));
            let got = p_suf.get(&2).copied().flatten().unwrap();
            assert!((got - 75.0).abs() < 1e-6, "{expr} -> {got}");
        }
        // Multi-assignment `.param` card with unbraced spaced arithmetic stays unresolved;
        // braced or unspaced forms on multi-assignment cards still resolve to 75.
        let p_multi_ambig = parse_smith_port_impedances_opt(
            ".param b=4 zz=25 + 50\nV1 in 0 ac 1 portnum 1 z0 {zz}\n.param c=4 z2={25 + 50} z3=25+50\nV2 o2 0 ac 1 portnum 2 z0 {z2}\nV3 o3 0 ac 1 portnum 3 z0 {z3}\n",
        );
        assert_eq!(p_multi_ambig.get(&1).copied(), Some(None));
        assert_eq!(p_multi_ambig.get(&2).copied(), Some(Some(75.0)));
        assert_eq!(p_multi_ambig.get(&3).copied(), Some(Some(75.0)));

        // Continuation-wrapped `.save / * keep / + all` and `.print / * keep / + sp s_1_1`
        // must be recognized as satisfied without appending duplicate default `.print sp` or `.save all`.
        let cont_ok = "test\nV1 in 0 ac 1 portnum 1 z0 50\nV2 out 0 ac 1 portnum 2 z0 75\n.sp lin 3 1k 3k\n.save\n* keep\n+ all\n.print\n* keep2\n+ sp s_1_1\n.end\n";
        let (_, d_cont_ok) = prepare_run_deck(cont_ok, None, SpiceAnalysis::Transient, None, &[]);
        assert!(!d_cont_ok.contains(".save all"), "folded .save + all already satisfies save: {d_cont_ok}");
        assert!(!d_cont_ok.contains(".print sp "), "folded .print + sp already satisfies print: {d_cont_ok}");

        // Malformed lone quote in z0 must return unresolved (`None`), never panic.
        let p_bad_quote = parse_smith_port_impedances_opt("test\nV1 in 0 portnum 1 z0 '\n.end\n");
        assert_eq!(p_bad_quote.get(&1).copied(), Some(None));

        // Smith zoom clamps to 1.0..=50.0 and recenters pan at 1.0.
        let z40 = SmithView::fit(0.0, 0.0, 400.0, 400.0, 40.0, 0.2, -0.3);
        assert_eq!(z40.zoom, 40.0);
        assert_eq!(z40.zoom_about_point(100.0, 100.0, 0.5), (0.0, 0.0));

        // Cross-analysis workbook substitution (`none`/`.tran`/`.ac` + workbook `.sp`, and
        // `.sp` + workbook `.ac`) must inject matching `.save all` / `.print` and drop stale prints.
        let bare_netlist = "test\nV1 in 0 dc 0 ac 1 portnum 1 z0 50\nR1 in out 100\nV2 out 0 dc 0 ac 1 portnum 2 z0 75\n.end\n";
        let (m1, d1) = prepare_run_deck(
            bare_netlist,
            Some(SpiceAnalysis::AcSweep),
            SpiceAnalysis::AcSweep,
            Some(".sp lin 3 1k 3k"),
            &[],
        );
        assert_eq!(m1, SpiceAnalysis::AcSweep);
        assert!(d1.contains(".save all") && d1.contains(".print sp "), "{d1}");
        assert!(!d1.contains(".print ac "), "{d1}");

        let tran_netlist = "test\nV1 in 0 dc 0 ac 1 portnum 1 z0 50\nR1 in out 100\nV2 out 0 dc 0 ac 1 portnum 2 z0 75\n.tran 1u 1m\n.print tran v(in)\n.end\n";
        let (_, d2) = prepare_run_deck(
            tran_netlist,
            Some(SpiceAnalysis::AcSweep),
            SpiceAnalysis::AcSweep,
            Some(".sp lin 3 1k 3k"),
            &[],
        );
        assert!(d2.contains(".save all") && d2.contains(".print sp "), "{d2}");
        assert!(!d2.contains(".print tran ") && !d2.contains(".print ac "), "{d2}");

        let sp_netlist = "test\nV1 in 0 dc 0 ac 1 portnum 1 z0 50\nR1 in out 100\nV2 out 0 dc 0 ac 1 portnum 2 z0 75\n.sp lin 3 1k 3k\n.save all\n.print sp s_1_1 s_2_2\n.end\n";
        let (_, d3) = prepare_run_deck(
            sp_netlist,
            Some(SpiceAnalysis::AcSweep),
            SpiceAnalysis::AcSweep,
            Some(".ac dec 10 1k 1meg"),
            &[],
        );
        assert!(d3.contains(".ac dec 10 1k 1meg") && d3.contains(".print ac "), "{d3}");
        assert!(!d3.contains(".print sp "), "{d3}");

        // Pure resistor readout suppresses sub-1e-6*Z0 L/C noise and `-0.00` formatting.
        let res_sig = SmithCursorSignal {
            name: "s_1_1".into(),
            color: 0x3B82F6,
            z0: Some(50.0),
            mag: 0.5,
            phase_deg: -0.0,
            re: 0.5,
            im: 0.0,
            impedance: Some((150.0, -1e-12)),
            vswr: 3.0,
            return_loss_db: -0.0,
            series_l: None,
            series_c: None,
        };
        let res_line = format_smith_cursor_signal(&res_sig);
        assert!(!res_line.contains("-0.00") && !res_line.contains("  |  L "), "{res_line}");

        // `.sp` command editor validation: numeric noise flag `0` / `1`, rejecting literal `donoise`
        let (sp_mode, sp_cmd) = parse_sim_analysis_command(".sp lin 3 1k 3k", "").unwrap();
        assert_eq!(sp_mode, SpiceAnalysis::AcSweep);
        assert_eq!(sp_cmd, ".sp lin 3 1k 3k");
        let (_, sp_noise) = parse_sim_analysis_command(".sp dec 10 1meg 1g 1", "").unwrap();
        assert_eq!(sp_noise, ".sp dec 10 1meg 1g 1");
        let (_, sp_no_noise) = parse_sim_analysis_command(".sp dec 10 1meg 1g 0", "").unwrap();
        assert_eq!(sp_no_noise, ".sp dec 10 1meg 1g 0");
        assert!(parse_sim_analysis_command(".sp dec 10 1meg 1g donoise", "").is_err());
    }

    #[test]
    fn smith_chart_toggle_stashes_transmission_roundtrips_workbook_and_exports_png() {
        let mut sim = SpiceSimState::default();
        // Non-SP run must refuse entering Smith mode.
        assert!(sim.toggle_smith_chart().is_err());

        // Raw `.sp` deck with `.save v(in)` (NOT `.save all`) and `.print sp` must still inject
        // `.save all` so batch ngspice saves S-parameter vectors, and a deck with `.print ac`
        // must still inject `.print sp`.
        let partial_save_sp = "test\nV1 in 0 dc 0 ac 1 portnum 1 z0 50\nR1 in out 100\nV2 out 0 dc 0 ac 1 portnum 2 z0 75\n.sp lin 3 1k 3k\n.save v(in)\n.print sp s_1_1 s_2_2\n.end\n";
        let (_, partial_prep) =
            prepare_run_deck(partial_save_sp, None, SpiceAnalysis::Transient, None, &[]);
        assert!(partial_prep.contains(".save all"), "must inject .save all beside .save v(in): {partial_prep}");
        assert!(partial_prep.contains(".save v(in)"), "must preserve existing .save v(in): {partial_prep}");

        // Raw `.sp` deck passes through `prepare_run_deck` without "Unsupported analysis"
        // and auto-injects `.save all` + `.print sp ...`.
        let raw_sp = "test\nV1 in 0 dc 0 ac 1 portnum 1 z0 75\nR1 in 0 150\nV2 out 0 dc 0 ac 1 portnum 2\nR2 out 0 25\n.sp lin 3 1k 3k\n.end\n";
        let (prep_mode, prep_deck) =
            prepare_run_deck(raw_sp, None, SpiceAnalysis::Transient, None, &[]);
        assert_eq!(prep_mode, SpiceAnalysis::AcSweep);
        assert!(!prep_deck.contains("Unsupported analysis"), "{prep_deck}");
        assert!(prep_deck.contains(".save all"), "{prep_deck}");
        assert!(prep_deck.contains(".print sp "), "{prep_deck}");

        // Bare S_i_j probe preservation is strictly scoped to `.sp` decks.
        assert_eq!(format_probe_for_print("S_1_1", false, true), Some(("S_1_1".to_string(), true)));
        assert_eq!(format_probe_for_print("S_1_1", false, false), Some(("v(S_1_1)".to_string(), false)));
        let probed_sp = apply_tuner_and_probes(
            &prep_deck,
            SpiceAnalysis::AcSweep,
            &[],
            &["S_1_1".into(), "S_2_2".into(), "S_2_1".into()],
        );
        assert!(probed_sp.contains(".print sp S_1_1"), "{probed_sp}");
        assert!(!probed_sp.contains(".print ac "), "{probed_sp}");

        // Populate an S-parameter run with S_1_1 (reflection) and S_2_1 (transmission).
        sim.deck = prep_deck.clone();
        sim.analysis = SpiceAnalysis::AcSweep;
        sim.result = Some(SpiceRunResult {
            waveforms: vec![
                SpiceWaveform {
                    name: "S_1_1".into(),
                    x_label: "frequency".into(),
                    x: vec![1e6, 1e7, 1e8],
                    y: vec![0.2, 0.5, 0.8],
                    phase_deg: vec![0.0, 45.0, -90.0],
                    color: 0x3B82F6,
                    visible: true,
                },
                SpiceWaveform {
                    name: "S_2_1".into(),
                    x_label: "frequency".into(),
                    x: vec![1e6, 1e7, 1e8],
                    y: vec![0.9, 0.7, 0.4],
                    phase_deg: vec![-10.0, -30.0, -60.0],
                    color: 0xF59E0B,
                    visible: true,
                },
            ],
            op_values: vec![],
            raw_log: String::new(),
        });

        // Toggle ON: stashes and hides S_2_1, keeps S_1_1 visible.
        assert_eq!(sim.toggle_smith_chart().unwrap(), true);
        assert!(sim.is_smith_mode());
        let wfs = &sim.result.as_ref().unwrap().waveforms;
        assert!(wfs[0].visible, "reflection S_1_1 stays visible");
        assert!(!wfs[1].visible, "transmission S_2_1 is stashed and hidden");

        // Smith cursor readout & PNG export work in Smith mode.
        let port_z0s = parse_smith_port_impedances(&sim.deck);
        let sro = compute_smith_cursor_readout(wfs, 0.5, &port_z0s, 50.0).unwrap();
        assert_eq!(sro.signals.len(), 1);
        assert_eq!(sro.signals[0].name, "S_1_1");
        let line = format_smith_cursor_signal(&sro.signals[0]);
        assert!(line.contains("S_1_1") && line.contains("VSWR") && line.contains("RL"));

        // Per-port Z0 control (port 1 = 50 Ohm with S11 = +0.5 -> 150 Ohm; port 2 = 75 Ohm with
        // S22 = -0.5 -> 25 Ohm; plus capacitive S11 at 1 kHz -> Z ~ -j159.155 Ohm, C ~ 1 uF).
        let multi_deck = "V1 in 0 dc 0 ac 1 portnum 1 z0 50\nR1 in 0 150\nV2 out 0 dc 0 ac 1 portnum 2 z0 75\nR2 out 0 25\n.sp lin 3 1k 3k\n.save all\n.print sp s_1_1 s_2_2 s_2_1\n.end\n";
        let multi_z0 = parse_smith_port_impedances(multi_deck);
        assert_eq!(multi_z0.get(&1).copied(), Some(50.0));
        assert_eq!(multi_z0.get(&2).copied(), Some(75.0));
        assert!(requested_print_sweeps(multi_deck)[1], ".print sp must register as frequency sweep");
        let multi_wfs = vec![
            SpiceWaveform {
                name: "s_1_1".into(),
                x_label: "frequency".into(),
                x: vec![1e3, 2e3, 3e3],
                y: vec![0.5, 0.5, 0.5],
                phase_deg: vec![0.0, 0.0, 0.0],
                color: 0x3B82F6,
                visible: true,
            },
            SpiceWaveform {
                name: "s_2_2".into(),
                x_label: "frequency".into(),
                x: vec![1e3, 2e3, 3e3],
                y: vec![0.5, 0.5, 0.5],
                phase_deg: vec![180.0, 180.0, 180.0],
                color: 0x10B981,
                visible: true,
            },
        ];
        let mro = compute_smith_cursor_readout(&multi_wfs, 0.0, &multi_z0, 50.0).unwrap();
        let (r1, x1) = mro.signals[0].impedance.unwrap();
        let (r2, x2) = mro.signals[1].impedance.unwrap();
        assert!((r1 - 150.0).abs() < 1e-6 && x1.abs() < 1e-6, "port 1 Z0=50 -> 150 Ohm, got ({r1}, {x1})");
        assert!((r2 - 25.0).abs() < 1e-6 && x2.abs() < 1e-6, "port 2 Z0=75 -> 25 Ohm, got ({r2}, {x2})");

        // Capacitive control: C1 = 1 uF at 1 kHz, Z0 = 50 -> S11 = 0.8203397 - j0.571877
        let (re_c, im_c) = (0.8203397_f64, -0.571877_f64);
        let (rc, xc) = gamma_to_impedance(re_c, im_c, 50.0).unwrap();
        assert!(rc.abs() < 1e-3 && (xc - (-159.155)).abs() < 0.05, "got ({rc}, {xc})");
        let cap = smith_series_capacitance(xc, 1e3).unwrap();
        assert!((cap - 1e-6).abs() < 1e-9, "got C={cap}");

        sim.set_smith_view(2.0, 0.25, -0.15);
        let png = sim.render_plot_png_bytes().unwrap();
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Workbook JSON persists smithMode, smithZoom, smithPanX/Y, and KiCad-format
        // smithStashedTraces ({vector, name, base_type}) without wrapping S_1_1 as V(S_1_1).
        let wbk = sim.save_workbook_json();
        assert!(wbk.contains("\"smithMode\": true"), "{wbk}");
        assert!(wbk.contains("\"smithZoom\": 2.0"), "{wbk}");
        assert!(wbk.contains("\"vector\": \"S_2_1\""), "{wbk}");
        assert!(wbk.contains("\"name\": \"S_2_1\""), "{wbk}");
        assert!(wbk.contains("\"base_type\": 0"), "{wbk}");
        assert!(!wbk.contains("V(S_1_1)"), "must not wrap S_1_1 as V(S_1_1): {wbk}");

        // Save in Smith mode -> load into fresh state -> toggle OFF BEFORE Run -> Save:
        // both raw S_1_1 and S_2_1 must be restored in `traces` with no V(...) wrapping.
        let mut loaded = SpiceSimState::default();
        loaded.deck = prep_deck.clone();
        loaded.load_workbook_json(&wbk).unwrap();
        assert!(loaded.is_smith_mode());
        assert_eq!(loaded.smith_view_params(), (2.0, 0.25, -0.15));
        // `run_probes()` includes stashed S_2_1 so Run in Smith mode fetches it too.
        let rp = loaded.run_probes();
        assert!(rp.iter().any(|p| p.eq_ignore_ascii_case("S_1_1")), "{rp:?}");
        assert!(rp.iter().any(|p| p.eq_ignore_ascii_case("S_2_1")), "{rp:?}");
        assert_eq!(loaded.toggle_smith_chart().unwrap(), false);
        assert!(!loaded.is_smith_mode());
        let wbk_restored = loaded.save_workbook_json();
        assert!(wbk_restored.contains("\"signal\": \"S_1_1\""), "{wbk_restored}");
        assert!(wbk_restored.contains("\"signal\": \"S_2_1\""), "{wbk_restored}");
        assert!(!wbk_restored.contains("V(S_1_1)"), "{wbk_restored}");
        assert!(!wbk_restored.contains("V(S_2_1)"), "{wbk_restored}");

        // Toggle OFF on original sim: restores S_2_1 visibility.
        assert_eq!(sim.toggle_smith_chart().unwrap(), false);
        assert!(!sim.is_smith_mode());
        let wfs_after = &sim.result.as_ref().unwrap().waveforms;
        assert!(wfs_after[0].visible);
        assert!(wfs_after[1].visible, "transmission S_2_1 restored on exit");
    }
}
