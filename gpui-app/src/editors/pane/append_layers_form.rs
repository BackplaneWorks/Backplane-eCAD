//! Pre-commit Map Layers form for Append Board (`DIALOG_MAP_LAYERS`).
use super::*;
use crate::editors::sexpr::Sexpr;
use crate::engine::{LayerMapRow, LayerPlan, duplicate_targets};

const LEAVE_OUT: &str = "(Leave out)";
const KEEP_NAMES: &str = "Keep this board's layer names";

#[derive(Default)]
pub(in crate::editors::pane) struct AppendLayersForm {
    pub(in crate::editors::pane) name: String,
    pub(in crate::editors::pane) text: String,
    /// Parsed incoming board items, cached once when opening the form so `append_layers_said`
    /// never re-parses the whole board on every render or dropdown change.
    pub(in crate::editors::pane) parsed_items: Vec<Sexpr>,
    pub(in crate::editors::pane) older: bool,
    pub(in crate::editors::pane) own_layers: Option<Sexpr>,
    pub(in crate::editors::pane) project_vars: Option<HashMap<String, String>>,
    pub(in crate::editors::pane) own_files: Option<Sexpr>,
    pub(in crate::editors::pane) own_chains: Option<Sexpr>,
    pub(in crate::editors::pane) own_variants: Option<Sexpr>,
    pub(in crate::editors::pane) plan: Option<LayerPlan>,
    /// Whether to wrap appended items in an outer group (matches KiCad `place_as_group`).
    pub(in crate::editors::pane) place_as_group: bool,
    /// When set, this Map Layers form belongs to a board design block placement (`(entry, place_as_group)`).
    pub(in crate::editors::pane) design_block: Option<(crate::editors::design_block_io::DesignBlockEntry, bool)>,
}

fn row_label(row: &LayerMapRow) -> String {
    if row.source_alias.is_empty() {
        row.source.clone()
    } else {
        format!("{} ({})", row.source, row.source_alias)
    }
}

impl Form {
    pub(super) fn lay_out_append_layers(&mut self, data: AppendLayersForm) {
        if let Some(plan) = &data.plan {
            self.head("Incoming layers");
            for row in &plan.rows {
                let mut choices = if row.copper {
                    plan.copper_choices.clone()
                } else {
                    vec![row.source.clone()]
                };
                choices.push(LEAVE_OUT.into());
                let initial = row
                    .target
                    .as_ref()
                    .and_then(|t| choices.iter().position(|c| c == t))
                    .unwrap_or(0);
                self.fields
                    .push(Field::new(&row_label(row), Value::One(choices, initial)));
            }
            self.tick(KEEP_NAMES, plan.keep_own_names);
        }
        self.append_layers = data;
        self.active = 1;
    }

    pub(super) fn chosen_append_layers(&self) -> (Vec<LayerMapRow>, bool) {
        let Some(plan) = &self.append_layers.plan else {
            return (vec![], true);
        };
        let mut rows = plan.rows.clone();
        for (i, row) in rows.iter_mut().enumerate() {
            // Field 0 is the section heading; row i is at field index i + 1.
            if let Some(Value::One(choices, at)) = self.fields.get(i + 1).map(|f| &f.value)
                && let Some(picked) = choices.get(*at)
            {
                row.target = (picked != LEAVE_OUT).then(|| picked.clone());
            }
        }
        let keep_own_names = self.is(KEEP_NAMES);
        (rows, keep_own_names)
    }

    pub(super) fn append_layers_said(&self) -> Result<String, String> {
        let (rows, _) = self.chosen_append_layers();
        if rows.iter().all(|r| r.target.is_none()) {
            return Err("All layers are left out. Map at least one layer".into());
        }
        let mut notes = vec![];
        for loss in crate::engine::count_layer_losses(&self.append_layers.parsed_items, &rows) {
            if !loss.is_empty() {
                notes.push(loss.summary());
            }
        }
        notes.extend(crate::engine::count_remap_effects(
            &self.append_layers.parsed_items,
            &rows,
        ));
        for (target, srcs) in duplicate_targets(&rows) {
            notes.push(format!(
                "Warning: {} map to {target} (nets may short)",
                srcs.join(", ")
            ));
        }
        if notes.is_empty() {
            Ok("Automatic layer match. Press Enter to place".into())
        } else {
            Ok(notes.join(". "))
        }
    }
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn open_append_layers(
        &mut self,
        path: PathBuf,
        data: AppendLayersForm,
    ) {
        let mut form = Form::new(Kind::AppendLayers, path, 0);
        form.lay_out_append_layers(data);
        form.settle();
        self.bulk = Some(form);
    }

    pub(super) fn apply_append_layers(&mut self) -> Result<(), String> {
        let (path, got, msg, design_block) = {
            let Some(form) = &self.bulk else {
                return Ok(());
            };
            let path = form.path.clone();
            let (rows, keep_own_names) = form.chosen_append_layers();
            let data = &form.append_layers;
            let own_layers = data
                .own_layers
                .as_ref()
                .ok_or_else(|| "Missing open board layers".to_owned())?;
            let opts = match &data.design_block {
                Some((entry, place_as_group)) => {
                    crate::engine::AppendBoardOptions::design_block(entry.lib_id(), *place_as_group)
                }
                None => crate::engine::AppendBoardOptions::plain_with_group(data.place_as_group),
            };
            let got = crate::engine::appended_with_options(
                &data.text,
                &data.name,
                own_layers,
                data.project_vars.as_ref(),
                data.own_files.as_ref(),
                data.own_chains.as_ref(),
                data.own_variants.as_ref(),
                Some((&rows, keep_own_names)),
                &opts,
            )?;
            let msg = crate::editors::pane::append_board::hint(&data.name, &got, data.older);
            (path, got, msg, data.design_block.clone())
        };
        if self.board()?.0.doc.path() != path {
            return Err("Another board is open now. Close this and append again".into());
        }
        let clip_text = got.clip.clone();
        self.hold_clip(got.clip)?;
        if let Some((entry, _)) = design_block {
            self.design_blocks.placing_block = Some((entry, clip_text));
            self.design_blocks.panel_error = None;
        }
        self.message = Some(msg);
        Ok(())
    }
}
