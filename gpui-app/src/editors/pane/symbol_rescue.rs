//! Keep the sheet's cached symbol when its original library is missing or its pins changed.
use super::super::export_symbols;
use super::*;
use crate::editors::{lib_tables, sexpr::Sexpr, symbol_browser};

fn pins(symbol: &Sexpr) -> Vec<Vec<String>> {
    let mut keys = Vec::new();
    for unit in std::iter::once(symbol).chain(symbol.all("symbol")) {
        let unit_key = unit
            .arg(0)
            .rsplitn(3, '_')
            .take(2)
            .collect::<Vec<_>>()
            .join("_");
        for pin in unit.all("pin") {
            let part = |k| pin.get(k).map(Sexpr::compact).unwrap_or_default();
            keys.push(vec![
                unit_key.clone(),
                pin.arg(0),
                part("number"),
                part("at"),
                part("length"),
            ]);
        }
    }
    keys.sort();
    keys
}

fn remap(ids: &[String], candidates: impl Iterator<Item = String>) -> BTreeMap<String, String> {
    let mut by_name: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for id in candidates {
        if let Some((_, name)) = id.split_once(':') {
            by_name.entry(name.to_owned()).or_default().insert(id);
        }
    }
    ids.iter()
        .filter(|id| !id.contains(':'))
        .filter_map(|id| {
            let matches = by_name.get(id)?;
            (matches.len() == 1).then(|| (id.clone(), matches.first().unwrap().clone()))
        })
        .collect()
}

impl KicadBloodPane {
    pub(in crate::editors::pane) fn remap_or_rescue(
        &mut self,
        rescue: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        self.open_edit_lib_links()?;
        let mut form = self.bulk.take().ok_or("No library links to inspect")?;
        let data = &form.edit_lib_links;
        let root = data.variant_root.as_deref().unwrap_or(&form.path);
        let folder = root.parent().unwrap_or(Path::new("."));
        let ids: Vec<_> = data
            .groups
            .iter()
            .map(|g| g.current_lib_id.clone())
            .collect();
        if !rescue {
            let sources = symbol_browser::discover_libraries(Some(folder));
            let map = remap(
                &ids,
                symbol_browser::scan(&sources).into_iter().map(|s| s.lib_id),
            );
            form.suggest_links(&map);
            self.bulk = Some(form);
            return Ok(());
        }
        let current = crate::engine::library_symbols(folder, ids.iter().map(String::as_str));
        let mut selected = BTreeMap::new();
        for (_, sheet) in &data.files {
            let Some(defs) = sheet.get("lib_symbols") else {
                continue;
            };
            for placed in sheet.all("symbol") {
                let Some(id) = placed.get("lib_id").map(|n| n.arg(0)) else {
                    continue;
                };
                let key = placed
                    .get("lib_name")
                    .map(|n| n.arg(0))
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| id.clone());
                let Some(def) = defs.all("symbol").find(|n| n.arg(0) == key) else {
                    continue;
                };
                if current
                    .get(&id)
                    .is_some_and(|d| d.as_ref().is_ok_and(|v| pins(v) == pins(def)))
                {
                    continue;
                }
                selected.insert(id, key.rsplit(':').next().unwrap_or(&key).to_owned());
            }
        }
        if selected.is_empty() {
            return Err("All placed symbols match the available library pins".into());
        }
        let mut files = data.files.clone();
        for (_, sheet) in &mut files {
            sheet.items_mut().retain(|n| {
                n.key() != "symbol"
                    || n.get("lib_id")
                        .is_some_and(|id| selected.contains_key(&id.arg(0)))
            });
        }
        let (version, defs) = export_symbols::collect_exported_symbols(&files, true)?;
        if !selected.values().all(|name| defs.contains_key(name)) {
            return Err("A cached symbol is missing".into());
        }
        let table = folder.join("sym-lib-table");
        let base = format!(
            "{}-rescue",
            root.file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .replace(':', "_")
        );
        let mut nick = base.clone();
        let mut n = 1;
        while folder.join(format!("{nick}.kicad_sym")).exists()
            || lib_tables::has_nickname(&table, &nick)?
        {
            n += 1;
            nick = format!("{base}-{n}");
        }
        let filename = format!("{nick}.kicad_sym");
        let output = folder.join(&filename);
        let proposal = selected
            .into_iter()
            .map(|(old, name)| (old, format!("{nick}:{name}")))
            .collect();
        form.suggest_links(&proposal);
        let question = window.prompt(
            gpui::PromptLevel::Info,
            &format!("Save {} cached symbols in {filename}?", defs.len()),
            Some("This adds a project library. Review the links before applying them."),
            &["Save Library", "Cancel"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if question.await.unwrap_or(1) != 0 {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                let result = (|| {
                    if this.bulk.is_some()
                        || this.sheet()?.doc.path() != form.path
                        || this.sheet()?.doc.revision() != form.revision
                    {
                        return Err("The schematic changed. Run Rescue Symbols again.".into());
                    }
                    export_symbols::write_symbol_library_file(&output, true, version, &defs)?;
                    if let Err(err) = lib_tables::register_library(
                        &table,
                        &nick,
                        &format!("${{KIPRJMOD}}/{filename}"),
                        "KiCad",
                    ) {
                        let _ = std::fs::remove_file(&output);
                        return Err(err);
                    }
                    this.bulk = Some(form);
                    Ok(())
                })();
                this.say(result);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

impl Form {
    fn suggest_links(&mut self, map: &BTreeMap<String, String>) {
        for (group, field) in self
            .edit_lib_links
            .groups
            .iter()
            .zip(self.fields.iter_mut().skip(1))
        {
            if let Some(target) = map.get(&group.current_lib_id) {
                field.value = Value::Text(TextBox::line(target.clone()));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    #[test]
    fn rescue_detects_moved_pins() {
        let a = crate::editors::sexpr::parse(
            "(symbol A (symbol A_1_1 (pin passive line (at 1 2) (number 1))))",
        )
        .unwrap();
        let b = crate::editors::sexpr::parse(
            "(symbol A (symbol A_1_1 (pin passive line (at 2 2) (number 1))))",
        )
        .unwrap();
        assert_ne!(pins(&a), pins(&b));
    }
    #[test]
    fn remap_only_unambiguous_legacy_links() {
        let ids = ["A", "B", "X:C"].map(String::from);
        let choices = ["X:A", "Y:A", "X:B", "Y:C"].map(String::from);
        assert_eq!(
            remap(&ids, choices.into_iter()),
            BTreeMap::from([("B".into(), "X:B".into())])
        );
    }
}
