//! KiCad's Set Variant Symbol Override (`eeschema.InteractiveEdit.setVariantSymbol`,
//! `sch_edit_tool.cpp:2728-2849`, `variant_symbol_utils.cpp:36-213`,
//! `sch_symbol.cpp:5416-5437`, `sch_screen.cpp:1586-1615`).
use super::*;
use crate::editors::sexpr::{self, Sexpr, list, quote};

const LIB_ID_FIELD: &str = "Library:Symbol";

fn norm_instance_path(p: &str) -> &str {
    let trimmed = p.trim_end_matches('/');
    if trimmed.is_empty() && p.starts_with('/') {
        "/"
    } else {
        trimmed
    }
}

fn find_instance_path_loc(
    item: &Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
) -> Result<Option<(usize, usize)>, String> {
    let Some(inst) = item.get("instances") else {
        return Ok(None);
    };
    let project = project.filter(|p| !p.is_empty());
    let mut all: Vec<(String, String, (usize, usize))> = Vec::new();
    for (pi, proj) in inst.items().iter().enumerate() {
        if proj.key() != "project" {
            continue;
        }
        let pname = proj.arg(0);
        for (ki, p) in proj.items().iter().enumerate() {
            if p.key() != "path" {
                continue;
            }
            all.push((pname.clone(), p.arg(0), (pi, ki)));
        }
    }
    if let Some(want) = sheet_path {
        let want_norm = norm_instance_path(want);
        all.retain(|a| norm_instance_path(&a.1) == want_norm);
        if let Some(proj) = project
            && let Some(hit) = all.iter().find(|a| a.0 == proj)
        {
            return Ok(Some(hit.2));
        }
        return match all.as_slice() {
            [] => Ok(None),
            [one] => Ok(Some(one.2)),
            many => Err(format!(
                "Symbol has {} project entries for sheet path '{want}'; open the active project first",
                many.len()
            )),
        };
    }
    if let Some(proj) = project
        && all.iter().any(|a| a.0 == proj)
    {
        all.retain(|a| a.0 == proj);
    }
    match all.as_slice() {
        [] => Ok(None),
        [one] => Ok(Some(one.2)),
        many => Err(format!(
            "Symbol has {} sheet instances; open the sheet from the hierarchy first",
            many.len()
        )),
    }
}

fn find_instance_path<'a>(
    item: &'a Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
) -> Option<&'a Sexpr> {
    let (pi, ki) = find_instance_path_loc(item, project, sheet_path).ok()??;
    let inst = item.get("instances")?;
    Some(&inst.items()[pi].items()[ki])
}

fn find_instance_path_mut<'a>(
    item: &'a mut Sexpr,
    project: Option<&str>,
    sheet_path: Option<&str>,
) -> Result<Option<&'a mut Sexpr>, String> {
    let Some((pi, ki)) = find_instance_path_loc(item, project, sheet_path)? else {
        return Ok(None);
    };
    let inst = item.get_mut("instances").unwrap();
    Ok(Some(&mut inst.items_mut()[pi].items_mut()[ki]))
}

/// KiCad schematic internal units: `10,000 IU / mm` (`100 nm`, `include/base_units.h:70`,
/// `sch_io_kicad_sexpr_parser.cpp:742-763,2130`).
pub(super) fn mm_to_sch_iu(mm: f64) -> i32 {
    if !mm.is_finite() {
        return 0;
    }
    (mm * 10_000.0)
        .round()
        .clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VariantPin {
    pub number: String,
    pub unit: i32,
    pub body_style: i32,
    pub pos_iu: (i32, i32),
    pub electrical_type: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct VariantSymbolInfo {
    pub unit_count: i32,
    pub body_style_count: i32,
    pub pins: Vec<VariantPin>,
}

fn word(n: &Sexpr, key: &str) -> String {
    n.get(key).map(|k| k.arg(0)).unwrap_or_default()
}

fn variant_name(v: &Sexpr) -> Option<String> {
    v.get("name")
        .map(|n| n.arg(0))
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let a = v.arg(0);
            (!a.is_empty()).then_some(a)
        })
}

/// Validate a target `Lib:Symbol` identifier.
pub(super) fn validate_variant_lib_id(raw: &str) -> Result<String, String> {
    let s = raw.trim();
    let Some((lib, sym)) = s.split_once(':') else {
        return Err(format!("'{s}' must be formatted as Library:Symbol."));
    };
    if lib.trim().is_empty() || sym.trim().is_empty() {
        return Err(format!("'{s}' must have both a library and a symbol name."));
    }
    Ok(s.to_owned())
}

/// Parse trailing `_<unit>_<style>` from a KiCad sub-symbol name.
fn sub_symbol_unit_style(name: &str) -> Option<(i32, i32)> {
    let mut parts = name.rsplitn(3, '_');
    let style: i32 = parts.next()?.parse().ok()?;
    let unit: i32 = parts.next()?.parse().ok()?;
    let _prefix = parts.next()?;
    Some((unit, style))
}

fn normalize_electrical_type(raw: &str) -> String {
    let t = raw.trim();
    if t.is_empty() || t == "inherit" {
        "unspecified".to_owned()
    } else {
        t.to_owned()
    }
}

/// Resolve and flatten a placed symbol's base library definition from the sheet's `(lib_symbols ...)`,
/// following `(extends ...)` chains with namespace-relative fallback (matching `quick_edits.rs`).
pub(super) fn resolve_base_lib_symbol(sheet: &Sexpr, sym: &Sexpr) -> Option<Sexpr> {
    let lib_syms = sheet.get("lib_symbols")?;
    let lib_id = word(sym, "lib_id");
    let lib_name = word(sym, "lib_name");
    let ns = lib_id.split_once(':').map(|(n, _)| n);

    let find_def = |key: &str| -> Option<&Sexpr> {
        lib_syms
            .all("symbol")
            .find(|s| s.arg(0) == key)
    };

    let mut cur = if !lib_name.is_empty() {
        find_def(&lib_name).or_else(|| find_def(&lib_id))?
    } else {
        find_def(&lib_id)?
    };
    let mut cur_ns = cur.arg(0).split_once(':').map(|(n, _)| n.to_owned()).or_else(|| ns.map(str::to_owned));

    for _ in 0..32 {
        let Some(ext) = cur.get("extends") else {
            return Some(cur.clone());
        };
        let parent_raw = ext.arg(0);
        if parent_raw.is_empty() {
            return Some(cur.clone());
        }
        let next = if parent_raw.contains(':') {
            find_def(&parent_raw)
        } else {
            cur_ns
                .as_deref()
                .and_then(|n| find_def(&format!("{n}:{parent_raw}")))
                .or_else(|| find_def(&parent_raw))
        };
        match next {
            Some(p) => {
                if let Some((n, _)) = p.arg(0).split_once(':') {
                    cur_ns = Some(n.to_owned());
                }
                cur = p;
            }
            None => return Some(cur.clone()),
        }
    }
    Some(cur.clone())
}

/// Extract unit count, body style count, and graphical pins (`GetGraphicalPins(ALL_UNITS,
/// ALL_BODY_STYLES)` — no logical stacked-pin expansion) from a flattened library symbol S-expr.
pub(super) fn extract_variant_symbol_info(def: &Sexpr) -> VariantSymbolInfo {
    let mut max_unit = 1i32;
    let mut max_style = 1i32;
    if let Some(styles) = def.get("body_styles") {
        // `lib_symbol.cpp:2386-2392`: `HasDeMorganBodyStyles()` (`(body_styles demorgan)`)
        // returns 2 even when all pins/drawings live in common style `_0`.
        let is_demorgan = styles
            .items()
            .iter()
            .skip(1)
            .any(|it| it.text() == "demorgan");
        let count = if is_demorgan {
            2
        } else {
            styles.items().len().saturating_sub(1) as i32
        };
        if count > max_style {
            max_style = count;
        }
    }
    let mut pins = Vec::new();
    for sub in def.all("symbol") {
        let Some((unit, style)) = sub_symbol_unit_style(&sub.arg(0)) else {
            continue;
        };
        if unit > max_unit {
            max_unit = unit;
        }
        if style > max_style {
            max_style = style;
        }
        for pin in sub.all("pin") {
            let electrical_type = normalize_electrical_type(&pin.arg(0));
            let number = pin.get("number").map(|n| n.arg(0)).unwrap_or_default();
            let (x_mm, y_mm) = pin
                .get("at")
                .map(|at| (at.num(0).unwrap_or(0.0), at.num(1).unwrap_or(0.0)))
                .unwrap_or((0.0, 0.0));
            pins.push(VariantPin {
                number,
                unit,
                body_style: style,
                pos_iu: (mm_to_sch_iu(x_mm), mm_to_sch_iu(y_mm)),
                electrical_type,
            });
        }
    }
    VariantSymbolInfo {
        unit_count: max_unit.max(1),
        body_style_count: max_style.max(1),
        pins,
    }
}

/// KiCad's `ValidateVariantSymbolCompatibility` (`variant_symbol_utils.cpp:44-184`).
pub(super) fn validate_variant_symbol_compat(
    base: &VariantSymbolInfo,
    candidate: &VariantSymbolInfo,
) -> Vec<String> {
    let mut issues = Vec::new();
    let base_units = base.unit_count.max(1);
    let cand_units = candidate.unit_count.max(1);
    if cand_units < base_units {
        issues.push(format!(
            "Candidate has {cand_units} unit(s), base requires {base_units}"
        ));
    }
    if base.body_style_count > 1 && candidate.body_style_count < base.body_style_count {
        issues.push(format!(
            "Candidate has {} body style(s), base requires {}",
            candidate.body_style_count, base.body_style_count
        ));
    }

    let mut matched = vec![false; candidate.pins.len()];
    for base_pin in &base.pins {
        let same_slot = |cand: &VariantPin| {
            cand.number == base_pin.number
                && cand.unit == base_pin.unit
                && cand.body_style == base_pin.body_style
        };
        let find_cand = |req_pos: bool, req_type: bool| -> Option<usize> {
            candidate.pins.iter().enumerate().find_map(|(i, c)| {
                if matched[i] || !same_slot(c) {
                    return None;
                }
                if req_pos && c.pos_iu != base_pin.pos_iu {
                    return None;
                }
                if req_type && c.electrical_type != base_pin.electrical_type {
                    return None;
                }
                Some(i)
            })
        };

        let cand_idx = find_cand(true, true)
            .or_else(|| find_cand(true, false))
            .or_else(|| find_cand(false, false));

        let Some(idx) = cand_idx else {
            issues.push(format!(
                "Unit {}, body style {}: pin '{}' not found in candidate",
                base_pin.unit, base_pin.body_style, base_pin.number
            ));
            continue;
        };

        matched[idx] = true;
        let cand_pin = &candidate.pins[idx];
        if cand_pin.pos_iu != base_pin.pos_iu {
            issues.push(format!(
                "Unit {}, body style {}: pin '{}' position mismatch ({},{}) vs ({},{})",
                base_pin.unit,
                base_pin.body_style,
                base_pin.number,
                base_pin.pos_iu.0,
                base_pin.pos_iu.1,
                cand_pin.pos_iu.0,
                cand_pin.pos_iu.1
            ));
        }
        if cand_pin.electrical_type != base_pin.electrical_type {
            issues.push(format!(
                "Unit {}, body style {}: pin '{}' type mismatch ('{}' vs '{}')",
                base_pin.unit,
                base_pin.body_style,
                base_pin.number,
                base_pin.electrical_type,
                cand_pin.electrical_type
            ));
        }
    }

    for (i, cand_pin) in candidate.pins.iter().enumerate() {
        if !matched[i] {
            issues.push(format!(
                "Unit {}, body style {}: candidate has extra pin '{}'",
                cand_pin.unit, cand_pin.body_style, cand_pin.number
            ));
        }
    }

    issues
}

/// Confirm the active design variant, hierarchy root, and sheet instance path did not change
/// (nor fail to read) while the dialog was open. `SetCurrentVariant` mutates only
/// `meta.current_variant` without changing `doc.mark()`, and switching a shared child sheet from
/// instance `A` to `B` can keep the same file, mark, and variant.
pub(super) fn check_set_variant_state(
    opened_variant: &str,
    live_variant: Result<Option<String>, String>,
    opened_root: Option<&Path>,
    live_root: Option<&Path>,
    opened_sheet_path: Option<&str>,
    live_sheet_path: Option<&str>,
) -> Result<(), String> {
    if live_root != opened_root || live_sheet_path != opened_sheet_path {
        return Err(
            "The active sheet instance changed while Set Variant Symbol was open. Close and reopen it."
                .into(),
        );
    }
    let live = live_variant?;
    if live.as_deref() != Some(opened_variant) {
        return Err(
            "The active design variant changed while Set Variant Symbol was open. Close and reopen it."
                .into(),
        );
    }
    Ok(())
}

/// Plan `eeschema.InteractiveEdit.setVariantSymbol`: validate pin compatibility against the base
/// symbol, update `(symbol_override ...)` on the active variant of the matching instance path,
/// and embed `candidate_def` into `(lib_symbols ...)` when `candidate_id != base_lib_id` and not
/// already present in `(lib_symbols ...)` (`sch_screen.cpp:1586-1615`).
/// Returns `Ok(None)` when the active variant already has the same `(symbol_override ...)`.
pub(super) fn plan_set_variant_symbol(
    sheet: &Sexpr,
    sym_uuid: &str,
    project: Option<&str>,
    sheet_path: Option<&str>,
    active_variant: &str,
    candidate_id: &str,
    candidate_def: &Sexpr,
) -> Result<Option<Vec<Sexpr>>, String> {
    if active_variant.is_empty() {
        return Err("Set Variant Symbol requires an active design variant.".into());
    }
    let candidate_id = validate_variant_lib_id(candidate_id)?;
    let sym = sheet
        .all("symbol")
        .find(|s| word(s, "uuid").eq_ignore_ascii_case(sym_uuid))
        .ok_or("Set Variant Symbol: symbol no longer exists on this sheet")?;
    let base_lib_id = word(sym, "lib_id");

    if let Some(base_def) = resolve_base_lib_symbol(sheet, sym) {
        let base_info = extract_variant_symbol_info(&base_def);
        let cand_info = extract_variant_symbol_info(candidate_def);
        let issues = validate_variant_symbol_compat(&base_info, &cand_info);
        if !issues.is_empty() {
            let bullets = issues
                .iter()
                .map(|i| format!("• {i}"))
                .collect::<Vec<_>>()
                .join("\n");
            return Err(format!(
                "The selected symbol '{candidate_id}' is not pin-compatible with the base symbol '{base_lib_id}':\n{bullets}"
            ));
        }
    }

    let mut copy = sym.clone();
    let Some(path_node) = find_instance_path_mut(&mut copy, project, sheet_path)? else {
        return Err("Set Variant Symbol: symbol has no instance for the active sheet".into());
    };

    if let Some(v) = path_node
        .items_mut()
        .iter_mut()
        .find(|c| c.key() == "variant" && variant_name(c).as_deref() == Some(active_variant))
    {
        if v.get("symbol_override")
            .is_some_and(|ov| ov.arg(0) == candidate_id)
        {
            return Ok(None);
        }
        v.items_mut().retain(|c| c.key() != "symbol_override");
        v.items_mut()
            .push(list("symbol_override", [quote(&candidate_id)]));
    } else {
        path_node.items_mut().push(list(
            "variant",
            [
                list("name", [quote(active_variant)]),
                list("symbol_override", [quote(&candidate_id)]),
            ],
        ));
    }

    let mut items = Vec::new();
    let already_embedded = sheet
        .get("lib_symbols")
        .is_some_and(|ls| ls.all("symbol").any(|s| s.arg(0) == candidate_id));
    if candidate_id != base_lib_id && !already_embedded {
        let mut def = candidate_def.clone();
        if def.items().len() > 1 {
            def.items_mut()[1] = quote(&candidate_id);
        }
        items.push(def);
    }
    items.push(copy);
    Ok(Some(items))
}

#[derive(Clone, Debug, Default)]
pub(super) struct SetVariantSymbolForm {
    pub mark: Option<crate::engine::Mark>,
    pub sym_uuid: String,
    pub reference: String,
    pub base_lib_id: String,
    pub active_variant: String,
    pub project: Option<String>,
    pub sheet_path: Option<String>,
    pub variant_root: Option<PathBuf>,
}

impl Form {
    pub(super) fn lay_out_set_variant_symbol(
        &mut self,
        data: SetVariantSymbolForm,
        initial_lib_id: &str,
    ) {
        self.text(LIB_ID_FIELD, initial_lib_id);
        self.set_variant_sym = data;
        self.active = 0;
    }

    fn set_variant_lib_id_input(&self) -> String {
        match self.fields.first().map(|f| &f.value) {
            Some(Value::Text(tb)) => tb.text.clone(),
            _ => String::new(),
        }
    }

    pub(super) fn set_variant_sym_said(&self) -> Result<String, String> {
        let raw = self.set_variant_lib_id_input();
        let target = validate_variant_lib_id(&raw)?;
        let label = if self.set_variant_sym.reference.is_empty() {
            &self.set_variant_sym.base_lib_id
        } else {
            &self.set_variant_sym.reference
        };
        Ok(format!(
            "Set variant '{}' override on {} to {}",
            self.set_variant_sym.active_variant, label, target
        ))
    }
}

impl KicadBloodPane {
    fn active_variant_for_schematic(
        variant_root: Option<&Path>,
        doc_handle: u64,
    ) -> Result<Option<String>, String> {
        match variant_root {
            Some(root) => crate::engine::agents::current_variant_for_path(root, 1),
            None => crate::engine::agents::current_variant(doc_handle, 1),
        }
    }

    pub(in crate::editors::pane) fn open_set_variant_symbol(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Set Variant Symbol is available on schematics only.".into());
        }
        let variant_root = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone());
        let raw_path = self.active_kicad_sheet_path().0;
        let sheet_path = (!raw_path.is_empty()).then_some(raw_path);
        let project = variant_root
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned());

        let (sheet, filter) = self.picked()?;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let _turn = sheet.doc.turn()?;
        let active_variant =
            Self::active_variant_for_schematic(variant_root.as_deref(), sheet.doc.handle())?
                .filter(|v| !v.is_empty())
                .ok_or("Set Variant Symbol requires an active design variant.")?;

        let raw_id = if let Some(&first) = sheet.tools.ordered().first() {
            first
        } else {
            let (tools, mut pick) = sheet.picking(filter);
            pick.hit(tools.at())
                .ok_or("Set Variant Symbol: select or hover over a symbol")?
        };
        let target = if crate::engine::is_piece(raw_id) {
            sheet.doc.owner(raw_id).unwrap_or(raw_id)
        } else {
            raw_id
        };
        if sheet.doc.kind(target)?.0 != "symbol" {
            return Err("Set Variant Symbol: select or hover over a schematic symbol".into());
        }
        let sym_uuid = sheet.doc.uuid(target)?;
        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let sym = tree
            .all("symbol")
            .find(|s| word(s, "uuid").eq_ignore_ascii_case(&sym_uuid))
            .ok_or("Set Variant Symbol: could not locate symbol in sheet")?;
        let base_lib_id = word(sym, "lib_id");
        let reference = sym
            .all("property")
            .find(|p| p.arg(0) == "Reference")
            .map(|p| p.arg(1))
            .unwrap_or_default();
        let current_override = find_instance_path(sym, project.as_deref(), sheet_path.as_deref())
            .and_then(|p| {
                p.all("variant")
                    .find(|v| variant_name(v).as_deref() == Some(active_variant.as_str()))
            })
            .and_then(|v| v.get("symbol_override"))
            .map(|ov| ov.arg(0))
            .filter(|s| !s.is_empty());
        let initial = current_override.as_deref().unwrap_or(&base_lib_id).to_owned();

        let mark = Some(sheet.doc.mark());
        let doc_path = sheet.doc.path().to_owned();
        let revision = sheet.doc.revision();

        let mut form = Form::new(Kind::SetVariantSymbol, doc_path, revision);
        form.lay_out_set_variant_symbol(
            SetVariantSymbolForm {
                mark,
                sym_uuid,
                reference,
                base_lib_id,
                active_variant,
                project,
                sheet_path,
                variant_root,
            },
            &initial,
        );
        form.settle();
        self.bulk = Some(form);
        Ok(())
    }

    pub(super) fn apply_set_variant_symbol(&mut self) -> Result<(), String> {
        let Some(form) = self.bulk.as_ref() else {
            return Ok(());
        };
        let candidate_id = validate_variant_lib_id(&form.set_variant_lib_id_input())?;
        let data = form.set_variant_sym.clone();
        let path = form.path.clone();

        let live_root = self.hierarchy.tree.as_ref().map(|t| t.root_file.clone());
        let raw_live_path = self.active_kicad_sheet_path().0;
        let live_sheet_path = (!raw_live_path.is_empty()).then_some(raw_live_path);

        let sheet = self.sheet()?;
        if sheet.doc.path() != path {
            return Err("Another schematic is open now. Close this and open it again.".into());
        }
        let _turn = sheet.doc.turn()?;
        if data.mark.is_some_and(|m| sheet.doc.mark() != m) {
            return Err(
                "The schematic changed while Set Variant Symbol was open. Close and reopen it."
                    .into(),
            );
        }
        check_set_variant_state(
            &data.active_variant,
            Self::active_variant_for_schematic(live_root.as_deref(), sheet.doc.handle()),
            data.variant_root.as_deref(),
            live_root.as_deref(),
            data.sheet_path.as_deref(),
            live_sheet_path.as_deref(),
        )?;

        // Resolve libraries from the owning project's root folder (`sch_edit_tool.cpp:2743` uses
        // `Prj()`), not an external child sheet's folder.
        let project_root = data.variant_root.as_deref().unwrap_or(&path);
        let folder = project_root.parent().unwrap_or(Path::new(".")).to_owned();
        let library = crate::engine::library_symbols(&folder, [candidate_id.as_str()]);
        let candidate_def = match library.get(&candidate_id) {
            Some(Ok(def)) => def,
            Some(Err(e)) => return Err(format!("Could not load symbol '{candidate_id}': {e}")),
            None => return Err(format!("Could not load symbol '{candidate_id}' from library.")),
        };

        let text = sheet.doc.text()?;
        let tree = sexpr::parse(&text)
            .map_err(|e| format!("{}: {e:?}", sheet.doc.path().display()))?;
        let Some(items) = plan_set_variant_symbol(
            &tree,
            &data.sym_uuid,
            data.project.as_deref(),
            data.sheet_path.as_deref(),
            &data.active_variant,
            &candidate_id,
            candidate_def,
        )?
        else {
            self.message = Some("Variant symbol override already set to that symbol".into());
            return Ok(());
        };

        sheet
            .doc
            .rewrite_without("Set Variant Symbol", &items, &[])?;
        sheet.refresh()?;
        self.sync();
        self.message = Some(format!(
            "Set variant '{}' symbol override to {}",
            data.active_variant, candidate_id
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;
    use core::prelude::v1::test;

    #[test]
    fn sch_iu_precision_matches_100nm_rounding_positive_and_negative() {
        let sym_at = |x: &str| {
            sexpr::parse(&format!(
                r#"(symbol "L:S"
                    (symbol "S_1_1"
                        (pin passive line (at {x} 0 0) (length 1) (name "~") (number "1"))))"#
            ))
            .unwrap()
        };
        let base_pos = extract_variant_symbol_info(&sym_at("1"));
        assert!(
            validate_variant_symbol_compat(&base_pos, &extract_variant_symbol_info(&sym_at("1.000049")))
                .is_empty(),
            "1.000049 rounds to 10000 IU (matches 1 mm)"
        );
        let diff_pos = validate_variant_symbol_compat(
            &base_pos,
            &extract_variant_symbol_info(&sym_at("1.000051")),
        );
        assert_eq!(diff_pos.len(), 1);
        assert!(diff_pos[0].contains("position mismatch"));

        let base_neg = extract_variant_symbol_info(&sym_at("-1"));
        assert!(
            validate_variant_symbol_compat(&base_neg, &extract_variant_symbol_info(&sym_at("-1.000049")))
                .is_empty(),
            "-1.000049 rounds to -10000 IU (matches -1 mm)"
        );
        let diff_neg = validate_variant_symbol_compat(
            &base_neg,
            &extract_variant_symbol_info(&sym_at("-1.000051")),
        );
        assert_eq!(diff_neg.len(), 1);
        assert!(diff_neg[0].contains("position mismatch"));
    }

    #[test]
    fn compat_checks_units_body_styles_pin_type_and_extra_missing_pins() {
        let base = extract_variant_symbol_info(
            &sexpr::parse(
                r#"(symbol "L:Base"
                    (symbol "Base_1_1"
                        (pin input line (at 0 0 0) (length 1) (name "A") (number "1"))
                        (pin inherit line (at 2.54 0 180) (length 1) (name "B") (number "2")))
                    (symbol "Base_2_1"
                        (pin output line (at 0 0 0) (length 1) (name "Y") (number "3")))
                    (symbol "Base_1_2"
                        (pin input line (at 0 0 0) (length 1) (name "A") (number "1"))))"#,
            )
            .unwrap(),
        );
        // Compatible candidate: `unspecified` matches `inherit`, same units & body styles.
        let ok_cand = extract_variant_symbol_info(
            &sexpr::parse(
                r#"(symbol "L:Alt"
                    (symbol "Alt_1_1"
                        (pin input line (at 0 0 0) (length 1) (name "A") (number "1"))
                        (pin unspecified line (at 2.54 0 180) (length 1) (name "B") (number "2")))
                    (symbol "Alt_2_1"
                        (pin output line (at 0 0 0) (length 1) (name "Y") (number "3")))
                    (symbol "Alt_1_2"
                        (pin input line (at 0 0 0) (length 1) (name "A") (number "1"))))"#,
            )
            .unwrap(),
        );
        assert!(validate_variant_symbol_compat(&base, &ok_cand).is_empty());

        // Incompatible: missing unit 2, missing body style 2, wrong type on pin 1, extra pin 9.
        let bad_cand = extract_variant_symbol_info(
            &sexpr::parse(
                r#"(symbol "L:Bad"
                    (symbol "Bad_1_1"
                        (pin output line (at 0 0 0) (length 1) (name "A") (number "1"))
                        (pin unspecified line (at 2.54 0 180) (length 1) (name "B") (number "2"))
                        (pin passive line (at 5.08 0 0) (length 1) (name "X") (number "9"))))"#,
            )
            .unwrap(),
        );
        let issues = validate_variant_symbol_compat(&base, &bad_cand);
        assert!(issues.iter().any(|s| s.contains("unit(s)")));
        assert!(issues.iter().any(|s| s.contains("body style(s)")));
        assert!(issues.iter().any(|s| s.contains("type mismatch")));
        assert!(issues.iter().any(|s| s.contains("not found in candidate")));
        assert!(issues.iter().any(|s| s.contains("extra pin '9'")));
    }

    #[test]
    fn plan_sets_override_embeds_new_lib_symbol_and_detects_noop() {
        let sheet = sexpr::parse(
            r#"(kicad_sch
                (lib_symbols
                    (symbol "Device:R"
                        (symbol "R_1_1"
                            (pin passive line (at 0 2.54 270) (length 1) (name "~") (number "1"))
                            (pin passive line (at 0 -2.54 90) (length 1) (name "~") (number "2")))))
                (symbol (lib_id "Device:R") (at 10 10 0) (unit 1) (uuid "11111111-0000-0000-0000-000000000001")
                    (property "Reference" "R1" (at 0 0 0))
                    (instances
                        (project "P"
                            (path "/A" (reference "R1") (unit 1))))))"#,
        )
        .unwrap();
        let cand = sexpr::parse(
            r#"(symbol "Device:R_US"
                (symbol "R_US_1_1"
                    (pin passive line (at 0 2.54 270) (length 1) (name "~") (number "1"))
                    (pin passive line (at 0 -2.54 90) (length 1) (name "~") (number "2"))))"#,
        )
        .unwrap();

        let items = plan_set_variant_symbol(
            &sheet,
            "11111111-0000-0000-0000-000000000001",
            Some("P"),
            Some("/A"),
            "Prod",
            "Device:R_US",
            &cand,
        )
        .unwrap()
        .expect("should produce lib_symbol + updated symbol");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].arg(0), "Device:R_US");
        assert!(items[1].compact().contains(r#"(symbol_override "Device:R_US")"#));

        // Re-applying same override on updated sheet is a no-op.
        let mut sheet2 = sheet.clone();
        sheet2.get_mut("lib_symbols").unwrap().items_mut().push(items[0].clone());
        let pos = sheet2.items().iter().position(|n| n.key() == "symbol").unwrap();
        sheet2.items_mut()[pos] = items[1].clone();
        assert!(
            plan_set_variant_symbol(
                &sheet2,
                "11111111-0000-0000-0000-000000000001",
                Some("P"),
                Some("/A"),
                "Prod",
                "Device:R_US",
                &cand,
            )
            .unwrap()
            .is_none()
        );
    }

    #[test]
    fn demorgan_body_styles_requires_two_styles_even_with_common_pins_only() {
        let base = extract_variant_symbol_info(
            &sexpr::parse(
                r#"(symbol "L:Gate"
                    (body_styles demorgan)
                    (symbol "Gate_1_0"
                        (pin input line (at 0 0 0) (length 1) (name "A") (number "1"))))"#,
            )
            .unwrap(),
        );
        assert_eq!(base.body_style_count, 2);
        let one_style = extract_variant_symbol_info(
            &sexpr::parse(
                r#"(symbol "L:GateOne"
                    (symbol "GateOne_1_0"
                        (pin input line (at 0 0 0) (length 1) (name "A") (number "1"))))"#,
            )
            .unwrap(),
        );
        assert_eq!(one_style.body_style_count, 1);
        let issues = validate_variant_symbol_compat(&base, &one_style);
        assert_eq!(issues.len(), 1);
        assert!(issues[0].contains("body style(s)"));

        let two_style = extract_variant_symbol_info(
            &sexpr::parse(
                r#"(symbol "L:GateTwo"
                    (body_styles demorgan)
                    (symbol "GateTwo_1_0"
                        (pin input line (at 0 0 0) (length 1) (name "A") (number "1"))))"#,
            )
            .unwrap(),
        );
        assert!(validate_variant_symbol_compat(&base, &two_style).is_empty());
    }

    #[test]
    fn check_set_variant_state_refuses_ipc_change_root_or_instance_change() {
        let root_a = Path::new("/proj/a.kicad_sch");
        let root_b = Path::new("/proj/b.kicad_sch");
        assert!(
            check_set_variant_state("A", Ok(Some("A".into())), Some(root_a), Some(root_a), Some("/root/A"), Some("/root/A"))
                .is_ok()
        );
        assert!(
            check_set_variant_state("A", Ok(Some("B".into())), Some(root_a), Some(root_a), Some("/root/A"), Some("/root/A"))
                .is_err()
        );
        assert!(
            check_set_variant_state("A", Ok(None), Some(root_a), Some(root_a), Some("/root/A"), Some("/root/A"))
                .is_err()
        );
        assert!(
            check_set_variant_state("A", Err("ipc down".into()), Some(root_a), Some(root_a), Some("/root/A"), Some("/root/A"))
                .is_err()
        );
        // Shared child A -> B keeps file, mark, and variant, so sheet_path change must refuse.
        assert!(
            check_set_variant_state("A", Ok(Some("A".into())), Some(root_a), Some(root_a), Some("/root/A"), Some("/root/B"))
                .is_err()
        );
        // Root switch must also refuse.
        assert!(
            check_set_variant_state("A", Ok(Some("A".into())), Some(root_a), Some(root_b), Some("/root/A"), Some("/root/A"))
                .is_err()
        );
    }
}
