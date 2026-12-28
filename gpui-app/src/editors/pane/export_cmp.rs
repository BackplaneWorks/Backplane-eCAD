//! KiCad's Export Footprint Association (`.cmp`) File
//! (`pcbnew.EditorControl.exportFootprintAssociations`,
//! `pcbnew/exporters/export_footprint_associations.cpp:32-88`).
use super::*;
use crate::editors::sexpr::{self, Sexpr};

/// Convert Unix seconds since 1970-01-01T00:00:00 to `YYYY-MM-DDTHH:MM:SS` (no `Z`, matching
/// KiCad's `GetISO8601CurrentDateTime()` at `common/string_utils.cpp:905-908`) using Howard
/// Hinnant's civil-from-days algorithm.
pub(super) fn iso8601_from_secs(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let hour = rem / 3_600;
    let min = (rem % 3_600) / 60;
    let sec = rem % 60;

    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = y + i64::from(m <= 2);

    format!("{year:04}-{m:02}-{d:02}T{hour:02}:{min:02}:{sec:02}")
}

fn iso8601_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    iso8601_from_secs(secs)
}

/// Normalize a single KiCad `KIID` (`common/kiid.cpp:125-147`): legacy 1–8 hex timestamps
/// expand to `00000000-0000-0000-0000-<12-hex-padded>`, and full UUIDs are lowercased.
pub(super) fn normalize_kiid(raw: &str) -> String {
    let lower = raw.to_ascii_lowercase();
    if !lower.is_empty()
        && lower.len() <= 8
        && lower.bytes().all(|b| b.is_ascii_hexdigit())
    {
        format!("00000000-0000-0000-0000-{lower:0>12}")
    } else {
        lower
    }
}

/// Normalize a KiCad `KIID_PATH` (`common/kiid.cpp:125-147,282,385,426`): normalize each
/// non-empty UUID/timestamp step and join with a single leading `/` (or empty when none).
pub(super) fn normalize_kiid_path(raw: &str) -> String {
    let parts: Vec<String> = raw
        .split('/')
        .filter(|s| !s.is_empty())
        .map(normalize_kiid)
        .collect();
    if parts.is_empty() {
        String::new()
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn footprint_field(fp: &Sexpr, prop_name: &str, legacy_kind: &str) -> String {
    for prop in fp.all("property") {
        let is_private = matches!(prop.items().get(1), Some(Sexpr::Atom(a)) if a == "private");
        let name_idx = if is_private { 2 } else { 1 };
        let val_idx = name_idx + 1;
        if prop
            .items()
            .get(name_idx)
            .is_some_and(|n| n.text() == prop_name)
        {
            return prop
                .items()
                .get(val_idx)
                .map(|v| v.text().to_owned())
                .unwrap_or_default();
        }
    }
    for t in fp.all("fp_text") {
        if t.arg(0) == legacy_kind {
            return t.arg(1);
        }
    }
    String::new()
}

/// Format KiCad's `.cmp` footprint association file from a parsed `.kicad_pcb` S-expression
/// (`export_footprint_associations.cpp:32-58`).
pub(super) fn format_cmp_file(board: &Sexpr, date_iso: &str) -> (String, usize) {
    let mut out = format!("Cmp-Mod V01 Created by PcbNew   date = {date_iso}\n");
    let mut count = 0usize;
    for fp in board
        .items()
        .iter()
        .filter(|n| matches!(n.key(), "footprint" | "module"))
    {
        let timestamp = fp
            .get("uuid")
            .or_else(|| fp.get("tstamp"))
            .map(|u| normalize_kiid(&u.arg(0)))
            .unwrap_or_default();
        let path = fp
            .get("path")
            .map(|p| normalize_kiid_path(&p.arg(0)))
            .unwrap_or_default();
        let raw_ref = footprint_field(fp, "Reference", "reference");
        let reference = if raw_ref.is_empty() { "[NoRef]" } else { &raw_ref };
        let raw_val = footprint_field(fp, "Value", "value");
        let value = if raw_val.is_empty() { "[NoVal]" } else { &raw_val };
        let fpid = fp.arg(0);

        out.push_str("\nBeginCmp\n");
        out.push_str(&format!("TimeStamp = {timestamp}\n"));
        out.push_str(&format!("Path = {path}\n"));
        out.push_str(&format!("Reference = {reference};\n"));
        out.push_str(&format!("ValeurCmp = {value};\n"));
        out.push_str(&format!("IdModule  = {fpid};\n"));
        out.push_str("EndCmp\n");
        count += 1;
    }
    out.push_str("\nEndListe\n");
    (out, count)
}

impl KicadBloodPane {
    pub(super) fn export_footprint_associations(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        if self.mode() != EditorMode::Pcb {
            return Err("Export Footprint Association (.cmp) is only available on boards.".into());
        }
        let sheet = self.board()?.0;
        if sheet.tools.busy() {
            return Err("Finish or cancel the active tool first.".into());
        }
        let _turn = sheet.doc.turn()?;
        let board_path = sheet.doc.path().to_owned();
        let text = sheet.doc.text()?;
        let tree =
            sexpr::parse(&text).map_err(|e| format!("{}: {e:?}", board_path.display()))?;
        let (cmp_text, count) = format_cmp_file(&tree, &iso8601_now());

        let dir = board_path.parent().unwrap_or(Path::new("."));
        let suggested = board_path.with_extension("cmp");
        let suggested_name = suggested.file_name().and_then(|n| n.to_str());
        let prompt = cx.prompt_for_new_path(dir, suggested_name);
        cx.spawn(async move |this, cx| {
            let note = match prompt.await {
                Ok(Ok(None)) => return,
                Ok(Ok(Some(dest))) => {
                    let shown = dest.display().to_string();
                    match cx
                        .background_executor()
                        .spawn(async move { std::fs::write(&dest, cmp_text) })
                        .await
                    {
                        Ok(()) => format!(
                            "Exported {} footprint{} to {shown}",
                            count,
                            if count == 1 { "" } else { "s" }
                        ),
                        Err(e) => format!("Failed to create file '{shown}': {e}"),
                    }
                }
                Ok(Err(e)) => e.to_string(),
                Err(e) => e.to_string(),
            };
            let _ = this.update(cx, |this, cx| {
                this.message = Some(note);
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn iso8601_handles_epoch_leap_day_and_regular_dates_without_z() {
        assert_eq!(iso8601_from_secs(0), "1970-01-01T00:00:00");
        // 2024-02-29T23:59:59
        assert_eq!(iso8601_from_secs(1_709_251_199), "2024-02-29T23:59:59");
        // 2026-01-01T12:34:56
        assert_eq!(iso8601_from_secs(1_767_270_896), "2026-01-01T12:34:56");
    }

    #[test]
    fn format_cmp_matches_kicad_format_for_modern_legacy_uppercase_and_variants() {
        let board = sexpr::parse(
            r#"(kicad_pcb
                (footprint "Resistor_SMD:R_0603_1608Metric"
                    (uuid "11111111-0000-0000-0000-00000000000A")
                    (path "/11111111-0000-0000-0000-00000000000A//22222222-0000-0000-0000-00000000000B/")
                    (property "Reference" "R1")
                    (property "Value" "10k ${TOL}")
                    (variant (name "Prod") (field (name "Value") (value "22k"))))
                (module "Capacitor_SMD:C_0402"
                    (tstamp 5ABCD123)
                    (path "/5ABCD123//1A/")
                    (fp_text reference "C1")
                    (fp_text value "100 nF"))
                (footprint "Package_SO:SOIC-8"
                    (uuid "33333333-0000-0000-0000-000000000003")
                    (property "Reference" "")
                    (property "Value" "")))"#,
        )
        .unwrap();

        let (text, count) = format_cmp_file(&board, "2026-01-01T00:00:00");
        assert_eq!(count, 3);
        let expected = concat!(
            "Cmp-Mod V01 Created by PcbNew   date = 2026-01-01T00:00:00\n\n",
            "BeginCmp\n",
            "TimeStamp = 11111111-0000-0000-0000-00000000000a\n",
            "Path = /11111111-0000-0000-0000-00000000000a/22222222-0000-0000-0000-00000000000b\n",
            "Reference = R1;\n",
            "ValeurCmp = 10k ${TOL};\n",
            "IdModule  = Resistor_SMD:R_0603_1608Metric;\n",
            "EndCmp\n\n",
            "BeginCmp\n",
            "TimeStamp = 00000000-0000-0000-0000-00005abcd123\n",
            "Path = /00000000-0000-0000-0000-00005abcd123/00000000-0000-0000-0000-00000000001a\n",
            "Reference = C1;\n",
            "ValeurCmp = 100 nF;\n",
            "IdModule  = Capacitor_SMD:C_0402;\n",
            "EndCmp\n\n",
            "BeginCmp\n",
            "TimeStamp = 33333333-0000-0000-0000-000000000003\n",
            "Path = \n",
            "Reference = [NoRef];\n",
            "ValeurCmp = [NoVal];\n",
            "IdModule  = Package_SO:SOIC-8;\n",
            "EndCmp\n\n",
            "EndListe\n",
        );
        assert_eq!(text, expected);
    }
}
