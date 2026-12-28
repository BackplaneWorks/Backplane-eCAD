//! KiCad's Schematic Syntax Help (`eeschema.InspectionTool.showBusSyntaxHelp`,
//! `eeschema/tools/sch_inspection_tool.cpp:312-323`, `eeschema/sch_label.cpp:2618-2635`,
//! `eeschema/sch_text_help.md`).
use super::*;
use crate::engine::resolution::{Kind as LineKind, Page, Part};

/// Build KiCad's read-only Schematic Syntax Help pages (Bus & Label Syntax + Text Markup & Variables).
pub(super) fn build_syntax_help_pages() -> Vec<Page> {
    let bus_lines = vec![
        (LineKind::Head, "Bus Vectors".into()),
        (LineKind::Item, "D[0..7] — 8-bit vector containing D0 through D7".into()),
        (LineKind::Item, "ADDR[15..0] — equivalent to ADDR[0..15] (enumerates ADDR0 through ADDR15)".into()),
        (LineKind::Gap, String::new()),
        (LineKind::Head, "Bus Groups & Aliases".into()),
        (LineKind::Item, "{SDA SCL} — anonymous bus group with members SDA and SCL".into()),
        (LineKind::Item, "I2C{SDA SCL} — prefixed bus group (I2C.SDA, I2C.SCL)".into()),
        (LineKind::Item, "USB1{D+ D-} — prefixed differential bus (USB1.D+, USB1.D-)".into()),
        (LineKind::Item, "{SPI} — bus alias defined via Create Bus Alias from Selection".into()),
        (LineKind::Item, "FLASH{SPI} — prefixed bus alias (FLASH.MOSI, FLASH.MISO, ...)".into()),
        (LineKind::Item, "MEM{A[0..15] D[0..7] ~{CS} ~{WE}} — mixed vectors and signals".into()),
        (LineKind::Text, "Note: text markup (~{}, ^{}, _{}) takes precedence over bus group braces; use backslash escapes when literal markup characters are needed.".into()),
        (LineKind::Gap, String::new()),
        (LineKind::Head, "Connecting to Buses".into()),
        (LineKind::Text, "Place a Bus Entry onto a bus wire and label the connected wire with a member name (or use Unfold from Bus).".into()),
    ];

    let text_lines = vec![
        (LineKind::Head, "Text Formatting".into()),
        (LineKind::Item, "^{superscript} — superscript (e.g. Driver Board^{Rev A})".into()),
        (LineKind::Item, "_{subscript} — subscript (e.g. D_{0} - D_{15})".into()),
        (LineKind::Item, "~{overbar} — active-low overbar (e.g. ~{CLK}, ~{RESET})".into()),
        (LineKind::Item, r"\${LITERAL}, \@{x+y}, \~, \^, \_, \\, \{, \} — backslash escapes for literal text".into()),
        (LineKind::Gap, String::new()),
        (LineKind::Head, "Text Variables & Table/Pin Functions".into()),
        (LineKind::Item, "${VARIABLE} — project, sheet, or title-block variable (e.g. ${REVISION})".into()),
        (LineKind::Item, "${R3:VALUE} — field VALUE of symbol R3".into()),
        (LineKind::Item, "${ROW}, ${COL}, ${ADDR} — 0-based schematic table cell indices (A0, B1, ...)".into()),
        (LineKind::Item, r#"${CELL("A0")} — value of another cell in the same table (table-only)"#.into()),
        (LineKind::Item, "${U1:PIN_NAME(5)}, ${U1:NET_NAME(1)}, ${J1:REFERENCE(3)} — symbol pin & net functions".into()),
        (LineKind::Gap, String::new()),
        (LineKind::Head, "Expressions".into()),
        (LineKind::Item, "@{2 + 3} — arithmetic expression (evaluates to 5)".into()),
        (LineKind::Item, "@{${ROW} + 1} — 1-based table row number".into()),
        (LineKind::Item, "@{if(condition, true_val, false_val)} — conditional text".into()),
    ];

    vec![
        Page {
            title: "Bus Syntax".into(),
            parts: vec![Part {
                name: String::new(),
                lines: bus_lines,
            }],
        },
        Page {
            title: "Text & Variables".into(),
            parts: vec![Part {
                name: String::new(),
                lines: text_lines,
            }],
        },
    ]
}

impl KicadBloodPane {
    pub(super) fn show_bus_syntax_help(&mut self) -> Result<(), String> {
        if self.mode() != EditorMode::Schematic {
            return Err("Syntax Help is available in the schematic editor.".into());
        }
        self.resolution = Some(resolution::Report::static_report(
            "Syntax Help",
            build_syntax_help_pages(),
        ));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn syntax_help_builds_bus_and_text_markup_pages() {
        let pages = build_syntax_help_pages();
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].title, "Bus Syntax");
        assert_eq!(pages[1].title, "Text & Variables");
        assert!(pages[0].parts[0].lines.iter().any(|(_, s)| s.contains("D[0..7]")));
        assert!(pages[0].parts[0].lines.iter().any(|(_, s)| s.contains("{SPI}")));
        assert!(pages[0].parts[0].lines.iter().any(|(_, s)| s.contains("equivalent to ADDR[0..15]")));
        assert!(pages[0].parts[0].lines.iter().any(|(_, s)| s.contains("Create Bus Alias from Selection")));
        assert!(pages[0].parts[0].lines.iter().any(|(_, s)| s.contains("USB1{D+ D-}")));
        assert!(pages[1].parts[0].lines.iter().any(|(_, s)| s.contains("~{overbar}")));
        assert!(pages[1].parts[0].lines.iter().any(|(_, s)| s.contains("${R3:VALUE}")));
        assert!(pages[1].parts[0].lines.iter().any(|(_, s)| s.contains(r#"${CELL("A0")}"#)));
        assert!(pages[1].parts[0].lines.iter().any(|(_, s)| s.contains("${U1:PIN_NAME(5)}")));
        assert!(pages[1].parts[0].lines.iter().any(|(_, s)| s.contains(r"\${LITERAL}")));
    }
}
