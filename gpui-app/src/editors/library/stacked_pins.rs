//! KiCad 10 stacked pin conversion and explosion (`eeschema.InteractiveEdit.convertStackedPins`,
//! `eeschema.InteractiveEdit.explodeStackedPin`, `symbol_editor_edit_tool.cpp:1144-1475`,
//! `common/string_utils.cpp:1825-2140`).
use crate::editors::library::node;
use crate::editors::sexpr::{Sexpr, atom, list, quote};
use std::collections::BTreeMap;

/// Structural characters that must be backslash-escaped inside stacked pin notation
/// (`common/string_utils.cpp:1827-1830`).
fn is_special_char(c: char) -> bool {
    matches!(c, '[' | ']' | ',' | '-' | '\\')
}

/// Escape structural characters in a single pin number (`EscapeStackedPinItem`).
pub(crate) fn escape_stacked_pin_item(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if is_special_char(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Unescape a stacked pin item; a backslash only escapes structural characters
/// (`common/string_utils.cpp:1835-1840`, `UnescapeStackedPinItem`).
fn unescape_stacked_pin_item(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && is_special_char(next)
        {
            out.push(next);
            chars.next();
        } else {
            out.push(c);
        }
    }
    out
}

/// Split stacked-pin inner content on unescaped commas (`SplitStackedPinItems`).
fn split_stacked_pin_items(inner: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && is_special_char(next)
        {
            cur.push(c);
            cur.push(next);
            chars.next();
        } else if c == ',' {
            parts.push(std::mem::take(&mut cur));
        } else {
            cur.push(c);
        }
    }
    parts.push(cur);
    parts
}

/// Find the byte index of the first unescaped `target` char (`FindUnescaped`).
fn find_unescaped(s: &str, target: char) -> Option<usize> {
    let mut iter = s.char_indices().peekable();
    while let Some((idx, c)) = iter.next() {
        if c == '\\'
            && let Some(&(_, next)) = iter.peek()
            && is_special_char(next)
        {
            iter.next();
        } else if c == target {
            return Some(idx);
        }
    }
    None
}

/// UTF-8-safe split into `(prefix, Option<non-negative i64>)` (`ParseAlphaNumericPin`).
fn split_alphanum_pin(s: &str) -> (&str, Option<i64>) {
    let prefix = s.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &s[prefix.len()..];
    if digits.is_empty() {
        return (s, None);
    }
    match digits.parse::<i64>() {
        Ok(v) if v >= 0 => (prefix, Some(v)),
        _ => (s, None),
    }
}

/// Expand KiCad stacked pin notation `[...]` into individual pin numbers
/// (`common/string_utils.cpp:1945-2140`). Returns `None` if `raw` is not valid stacked notation
/// or expands to fewer than 2 pins.
pub(crate) fn expand_stacked_pin_numbers(raw: &str) -> Option<Vec<String>> {
    let inner = raw.strip_prefix('[')?.strip_suffix(']')?;
    let mut out = Vec::new();
    for part in split_stacked_pin_items(inner) {
        let trimmed = part.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(dash) = find_unescaped(trimmed, '-') {
            let start_txt = unescape_stacked_pin_item(&trimmed[..dash]).trim().to_owned();
            let end_txt = unescape_stacked_pin_item(&trimmed[dash + 1..]).trim().to_owned();
            let (sp, sv) = split_alphanum_pin(&start_txt);
            let (ep, ev) = split_alphanum_pin(&end_txt);
            let (Some(sv), Some(ev)) = (sv, ev) else {
                return None;
            };
            if sp != ep || sv > ev || ev - sv > 10_000 {
                return None;
            }
            for v in sv..=ev {
                if sp.is_empty() {
                    out.push(v.to_string());
                } else {
                    out.push(format!("{sp}{v}"));
                }
            }
        } else {
            let lit = unescape_stacked_pin_item(trimmed).trim().to_owned();
            if !lit.is_empty() {
                out.push(lit);
            }
        }
    }
    (out.len() > 1).then_some(out)
}

/// KiCad `ConvertStackedPins` sort: numeric `i64` first (ascending), then lexicographic
/// (`symbol_editor_edit_tool.cpp:1205-1228`).
fn cmp_convert_pin_numbers(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<i64>(), b.parse::<i64>()) {
        (Ok(na), Ok(nb)) => na.cmp(&nb),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

/// Deterministic total-order sort for `ExplodeStackedPin`: sorts lexically first, then sorts
/// purely numeric entries numerically in place across the numeric-slot positions. This preserves
/// `[2,10A] -> ["10A","2"]` and numeric ordering `[2,10] -> ["2","10"]` while remaining
/// permutation-invariant on mixed triples like `[2,10,10A]`.
fn sort_explode_pin_numbers(items: &mut [String]) {
    items.sort();
    let num_slots: Vec<usize> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, s)| s.parse::<i64>().ok().map(|_| idx))
        .collect();
    let mut nums: Vec<(i64, String)> = num_slots
        .iter()
        .map(|&idx| (items[idx].parse::<i64>().unwrap(), items[idx].clone()))
        .collect();
    nums.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    for (slot, (_, val)) in num_slots.into_iter().zip(nums) {
        items[slot] = val;
    }
}

/// Build KiCad stacked pin notation `[...]` with per-prefix range collapsing
/// (`symbol_editor_edit_tool.cpp:1232-1356`).
pub(crate) fn build_stacked_notation(pin_numbers: &[String]) -> String {
    let mut prefix_groups: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    let mut non_numeric: Vec<String> = Vec::new();

    for num_str in pin_numbers {
        if num_str.is_empty() {
            non_numeric.push("(empty)".into());
            continue;
        }
        let (prefix, val) = split_alphanum_pin(num_str);
        if let Some(v) = val {
            prefix_groups.entry(prefix.to_owned()).or_default().push(v);
        } else {
            non_numeric.push(num_str.clone());
        }
    }

    let mut result = String::new();
    for (prefix, mut numbers) in prefix_groups {
        if !result.is_empty() {
            result.push(',');
        }
        let esc_prefix = escape_stacked_pin_item(&prefix);
        numbers.sort_unstable();

        let mut i = 0;
        while i < numbers.len() {
            if i > 0 {
                result.push(',');
            }
            let start = numbers[i];
            let mut end = start;
            while i + 1 < numbers.len() && numbers[i + 1] == numbers[i] + 1 {
                i += 1;
                end = numbers[i];
            }
            if end > start + 1 {
                result.push_str(&format!("{esc_prefix}{start}-{esc_prefix}{end}"));
            } else if end == start + 1 {
                result.push_str(&format!("{esc_prefix}{start},{esc_prefix}{end}"));
            } else {
                result.push_str(&format!("{esc_prefix}{start}"));
            }
            i += 1;
        }
    }

    for non_num in non_numeric {
        if !result.is_empty() {
            result.push(',');
        }
        result.push_str(&escape_stacked_pin_item(&non_num));
    }

    format!("[{result}]")
}

/// Quantize schematic mm coordinates to KiCad schematic IU (`10,000 IU / mm`, 100 nm).
fn pin_pos_iu(pin: &Sexpr) -> Option<[i64; 2]> {
    let [x, y] = pin.xy("at")?;
    Some([(x * 10_000.0).round() as i64, (y * 10_000.0).round() as i64])
}

fn pin_number(pin: &Sexpr) -> String {
    pin.get("number").map(|n| n.arg(0)).unwrap_or_default()
}

fn set_pin_number(pin: &mut Sexpr, number: &str) {
    if let Some(num_node) = pin.get_mut("number")
        && num_node.items().len() > 1
    {
        num_node.items_mut()[1] = quote(number);
    } else {
        pin.items_mut().push(list("number", [quote(number)]));
    }
}

fn set_pin_visible(pin: &mut Sexpr, visible: bool) {
    pin.items_mut()
        .retain(|c| c.key() != "hide" && c.text() != "hide");
    if !visible {
        pin.items_mut().push(list("hide", [atom("yes")]));
    }
}

/// Collect all `(outer, inner)` pin indices across all sub-symbols of `cell`.
fn all_pins(cell: &Sexpr) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (outer, sub) in cell.items().iter().enumerate().skip(1) {
        if sub.key() != "symbol" {
            continue;
        }
        for (inner, item) in sub.items().iter().enumerate().skip(1) {
            if item.key() == "pin" {
                out.push((outer, inner));
            }
        }
    }
    out
}

/// Convert stacked pins at the same location into a single pin with stacked notation
/// (`eeschema.InteractiveEdit.convertStackedPins`, `symbol_editor_edit_tool.cpp:1144-1391`).
pub(crate) fn convert_stacked_pins(cell: &Sexpr, selected_ids: &[u64]) -> Result<Sexpr, String> {
    if cell.get("extends").is_some() {
        return Err("Cannot edit pins of a derived symbol.".into());
    }

    let mut targets: Vec<(usize, usize)> = Vec::new();
    if selected_ids.len() == 1
        && let Some(sel) = node(cell, selected_ids[0])
        && sel.key() == "pin"
    {
        let pos = pin_pos_iu(sel).ok_or("Selected pin has no position.")?;
        for (outer, inner) in all_pins(cell) {
            let p = &cell.items()[outer].items()[inner];
            if pin_pos_iu(p) == Some(pos) {
                targets.push((outer, inner));
            }
        }
    } else {
        for &id in selected_ids {
            let (outer, inner) = ((id >> 32) as usize, id as u32 as usize);
            if outer > 0
                && let Some(p) = node(cell, id)
                && p.key() == "pin"
                && !targets.contains(&(outer, inner))
            {
                targets.push((outer, inner));
            }
        }
    }

    if targets.len() < 2 {
        return Err("At least two pins are needed to convert to stacked pins.".into());
    }

    let first_pos = pin_pos_iu(&cell.items()[targets[0].0].items()[targets[0].1])
        .ok_or("Pin has no position.")?;
    for &(outer, inner) in &targets[1..] {
        let p = &cell.items()[outer].items()[inner];
        if pin_pos_iu(p) != Some(first_pos) {
            return Err("All pins must be at the same location.".into());
        }
    }

    targets.sort_by(|&(oa, ia), &(ob, ib)| {
        let na = pin_number(&cell.items()[oa].items()[ia]);
        let nb = pin_number(&cell.items()[ob].items()[ib]);
        cmp_convert_pin_numbers(&na, &nb)
    });

    let numbers: Vec<String> = targets
        .iter()
        .map(|&(o, i)| pin_number(&cell.items()[o].items()[i]))
        .collect();
    let stacked = build_stacked_notation(&numbers);

    let mut next = cell.clone();
    let (master_o, master_i) = targets[0];
    set_pin_number(&mut next.items_mut()[master_o].items_mut()[master_i], &stacked);

    // Remove all other converted pins in reverse index order per sub-symbol.
    let mut to_remove: Vec<(usize, usize)> = targets[1..].to_vec();
    to_remove.sort_unstable_by(|a, b| b.cmp(a));
    for (o, i) in to_remove {
        next.items_mut()[o].items_mut().remove(i);
    }

    Ok(next)
}

/// Explode a single selected pin with stacked notation `[...]` into individual pins
/// (`eeschema.InteractiveEdit.explodeStackedPin`, `symbol_editor_edit_tool.cpp:1392-1475`).
pub(crate) fn explode_stacked_pin(cell: &Sexpr, selected_ids: &[u64]) -> Result<Sexpr, String> {
    if cell.get("extends").is_some() {
        return Err("Cannot edit pins of a derived symbol.".into());
    }
    if selected_ids.len() != 1 {
        return Err("Select a single pin with stacked notation to explode.".into());
    }
    let id = selected_ids[0];
    let (outer, inner) = ((id >> 32) as usize, id as u32 as usize);
    let Some(pin) = node(cell, id).filter(|n| n.key() == "pin" && outer > 0) else {
        return Err("Select a single pin with stacked notation to explode.".into());
    };

    let raw = pin_number(pin);
    let mut expanded = expand_stacked_pin_numbers(&raw)
        .ok_or("Selected pin does not have valid stacked notation.")?;
    sort_explode_pin_numbers(&mut expanded);

    let mut next = cell.clone();
    let template = next.items()[outer].items()[inner].clone();

    // Update original pin to first (smallest) number and make it visible.
    {
        let master = &mut next.items_mut()[outer].items_mut()[inner];
        set_pin_number(master, &expanded[0]);
        set_pin_visible(master, true);
    }

    // Clone remaining pins as hidden; demote `power_in` to `passive` so hidden clones do not act
    // as global labels, and keep `(alternate ...)` only on the original pin
    // (`symbol_editor_edit_tool.cpp:1448-1467`).
    let mut clones = Vec::with_capacity(expanded.len() - 1);
    for num_str in &expanded[1..] {
        let mut clone = template.clone();
        if clone.items().get(1).is_some_and(|t| t.text() == "power_in") {
            clone.items_mut()[1] = atom("passive");
        }
        clone.items_mut().retain(|c| c.key() != "alternate");
        set_pin_number(&mut clone, num_str);
        set_pin_visible(&mut clone, false);
        clones.push(clone);
    }

    let sub = next.items_mut()[outer].items_mut();
    for (offset, clone) in clones.into_iter().enumerate() {
        sub.insert(inner + 1 + offset, clone);
    }

    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editors::sexpr;

    fn pin_id(outer: usize, inner: usize) -> u64 {
        ((outer as u64) << 32) | (inner as u64)
    }

    #[test]
    fn converts_stacked_pins_with_range_collapsing_and_escaping() {
        let sym = sexpr::parse(
            r#"(symbol "U"
                (symbol "U_1_1"
                    (pin power_in line (at 0 0 0) (length 2.54) (name "GND" (effects (font (size 1.27 1.27)))) (number "3" (effects (font (size 1.27 1.27)))))
                    (pin passive line (at 0 0 0) (length 2.54) (name "GND" (effects (font (size 1.27 1.27)))) (number "1" (effects (font (size 1.27 1.27)))) (hide yes))
                    (pin passive line (at 0 0 0) (length 2.54) (name "GND" (effects (font (size 1.27 1.27)))) (number "2" (effects (font (size 1.27 1.27)))) (hide yes))
                    (pin passive line (at 5.08 0 0) (length 2.54) (name "VCC" (effects (font (size 1.27 1.27)))) (number "4" (effects (font (size 1.27 1.27)))))))"#,
        )
        .unwrap();

        // Single pin selected at (0,0) gathers all 3 co-located pins, sorts numerically, collapses 1..=3.
        let out = convert_stacked_pins(&sym, &[pin_id(2, 2)]).unwrap();
        let pins: Vec<&Sexpr> = out.items()[2].all("pin").collect();
        assert_eq!(pins.len(), 2);
        assert_eq!(pin_number(pins[0]), "[1-3]");
        assert_eq!(pin_number(pins[1]), "4");

        // Multi-selection at different locations is rejected.
        assert!(convert_stacked_pins(&sym, &[pin_id(2, 2), pin_id(2, 5)]).is_err());

        // Escaping & mixed alphanumeric prefixes & UTF-8.
        assert_eq!(
            build_stacked_notation(&[
                "A1".into(),
                "A2".into(),
                "A3".into(),
                "B1".into(),
                "B2".into(),
                "foo,bar3".into(),
                "GND".into(),
            ]),
            "[A1-A3,B1,B2,foo\\,bar3,GND]"
        );
        assert_eq!(
            expand_stacked_pin_numbers("[µ1-µ3]").unwrap(),
            vec!["µ1", "µ2", "µ3"]
        );
        assert_eq!(
            expand_stacked_pin_numbers("[A\\-B,3]").unwrap(),
            vec!["A-B", "3"]
        );
        assert!(expand_stacked_pin_numbers("[A1-3]").is_none());
        assert!(expand_stacked_pin_numbers("[1,4-2]").is_none());
    }

    #[test]
    fn explodes_stacked_pin_and_demotes_hidden_power_in_to_passive() {
        let sym = sexpr::parse(
            r#"(symbol "U"
                (symbol "U_1_1"
                    (pin power_in line (at 0 0 0) (length 2.54)
                        (name "GND" (effects (font (size 1.27 1.27))))
                        (number "[3,1,2]" (effects (font (size 1.27 1.27))))
                        (hide yes)
                        (alternate "ALT" input line))))"#,
        )
        .unwrap();

        let out = explode_stacked_pin(&sym, &[pin_id(2, 2)]).unwrap();
        let pins: Vec<&Sexpr> = out.items()[2].all("pin").collect();
        assert_eq!(pins.len(), 3);

        // First pin: smallest number ("1"), visible, keeps power_in and alternate.
        assert_eq!(pin_number(pins[0]), "1");
        assert_eq!(pins[0].items()[1].text(), "power_in");
        assert!(pins[0].get("hide").is_none());
        assert!(pins[0].get("alternate").is_some());

        // Remaining pins: "2" and "3", hidden, demoted from power_in to passive, no alternates.
        for (idx, expected) in [(1, "2"), (2, "3")] {
            assert_eq!(pin_number(pins[idx]), expected);
            assert_eq!(pins[idx].items()[1].text(), "passive");
            assert_eq!(pins[idx].get("hide").unwrap().arg(0), "yes");
            assert!(pins[idx].get("alternate").is_none());
        }
    }

    #[test]
    fn stacked_pin_edge_cases_match_kicad_controls() {
        // 10,000 IU/mm rounding: X=1.0 and X=1.000051 differ even though within 100 nm.
        let iu_sym = sexpr::parse(
            r#"(symbol "U"
                (symbol "U_1_1"
                    (pin passive line (at 1 0 0) (length 2.54) (name "A") (number "1"))
                    (pin passive line (at 1.000051 0 0) (length 2.54) (name "A") (number "2"))
                    (rectangle (start 0 0) (end 2 2))))"#,
        )
        .unwrap();
        assert!(convert_stacked_pins(&iu_sym, &[pin_id(2, 2)]).is_err());
        // Pin + graphic takes multi-selection branch and fails with only 1 pin.
        assert!(convert_stacked_pins(&iu_sym, &[pin_id(2, 2), pin_id(2, 4)]).is_err());

        // Convert A2 and A10 with different names/types: A10 survives lexicographic sort,
        // while stacked notation reads [A2,A10].
        let alpha_sym = sexpr::parse(
            r#"(symbol "U"
                (symbol "U_1_1"
                    (pin input line (at 0 0 0) (length 2.54) (name "FIRST") (number "A2"))
                    (pin output line (at 0 0 0) (length 2.54) (name "SURVIVOR") (number "A10"))))"#,
        )
        .unwrap();
        let out = convert_stacked_pins(&alpha_sym, &[pin_id(2, 2), pin_id(2, 3)]).unwrap();
        let pins: Vec<&Sexpr> = out.items()[2].all("pin").collect();
        assert_eq!(pins.len(), 1);
        assert_eq!(pin_number(pins[0]), "[A2,A10]");
        assert_eq!(pins[0].items()[1].text(), "output");
        assert_eq!(pins[0].get("name").unwrap().arg(0), "SURVIVOR");

        // Explode [2,10A]: lexical order for mixed pairs leaves 10A visible, 2 hidden.
        let mixed = sexpr::parse(
            r#"(symbol "U"
                (symbol "U_1_1"
                    (pin input line (at 0 0 0) (length 2.54) (name "P") (number "[2,10A]"))))"#,
        )
        .unwrap();
        let exp = explode_stacked_pin(&mixed, &[pin_id(2, 2)]).unwrap();
        let epins: Vec<&Sexpr> = exp.items()[2].all("pin").collect();
        assert_eq!(epins.len(), 2);
        assert_eq!(pin_number(epins[0]), "10A");
        assert!(epins[0].get("hide").is_none());
        assert_eq!(pin_number(epins[1]), "2");
        assert_eq!(epins[1].get("hide").unwrap().arg(0), "yes");

        // Permutation invariance on mixed triples [2,10,10A], [10,10A,2], [10A,2,10]:
        // all three produce the exact same visible master and order.
        let mut results = Vec::new();
        for spec in ["[2,10,10A]", "[10,10A,2]", "[10A,2,10]"] {
            let s = sexpr::parse(&format!(
                r#"(symbol "U" (symbol "U_1_1" (pin power_in line (at 0 0 0) (length 2.54) (name "P") (number "{spec}"))))"#
            ))
            .unwrap();
            let e = explode_stacked_pin(&s, &[pin_id(2, 2)]).unwrap();
            let nums: Vec<String> = e.items()[2].all("pin").map(pin_number).collect();
            results.push(nums);
        }
        assert_eq!(results[0], results[1]);
        assert_eq!(results[1], results[2]);
    }
}
