//! Analyses whose output is a collection of plots or named scalar quantities.
use super::{parse_sim_analysis_command, parse_spice_arg_or_expr};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Noise,
    Sensitivity,
    Distortion,
    PoleZero,
    Transfer,
}

impl Kind {
    pub fn from_token(token: &str) -> Option<Self> {
        match token {
            ".noise" => Some(Self::Noise),
            ".sens" => Some(Self::Sensitivity),
            ".disto" => Some(Self::Distortion),
            ".pz" => Some(Self::PoleZero),
            ".tf" => Some(Self::Transfer),
            _ => None,
        }
    }
    pub fn names(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Noise => ("noise", "NOISE", "Noise"),
            Self::Sensitivity => ("sens", "SENS", "Sensitivity"),
            Self::Distortion => ("disto", "DISTO", "Distortion"),
            Self::PoleZero => ("pz", "PZ", "Pole-zero"),
            Self::Transfer => ("tf", "TF", "Transfer function"),
        }
    }
    pub fn validate(self, args: &[String]) -> Result<(), String> {
        let output = |s: &str| {
            let low = s.to_ascii_lowercase();
            (low.starts_with("v(") || low.starts_with("i("))
                && low.ends_with(')')
                && low.len() > 3
                && !low[2..low.len() - 1].contains(['(', ')'])
        };
        let sweep = |fields: &[String]| {
            parse_sim_analysis_command(&format!(".ac {}", fields.join(" ")), "").map(|_| ())
        };
        match self {
            Self::Noise if matches!(args.len(), 6 | 7) && output(&args[0]) => {
                if args.len() == 7 && args[6].parse::<u32>().is_err() {
                    return Err("Use a nonnegative integer for the noise summary interval.".into());
                }
                sweep(&args[2..6])
            }
            Self::Sensitivity if args.len() == 1 && output(&args[0]) => Ok(()),
            Self::Sensitivity
                if args.len() == 6 && output(&args[0]) && args[1].eq_ignore_ascii_case("ac") =>
            {
                sweep(&args[2..])
            }
            Self::Distortion if matches!(args.len(), 4 | 5) => {
                if let Some(ratio) = args.get(4) {
                    if !matches!(parse_spice_arg_or_expr(ratio), Ok(None))
                        && !matches!(parse_spice_arg_or_expr(ratio),Ok(Some(x)) if x > 0.0 && x < 1.0)
                    {
                        return Err("Use a tone ratio between zero and one.".into());
                    }
                }
                sweep(&args[..4])
            }
            Self::Transfer if args.len() == 2 && output(&args[0]) => Ok(()),
            Self::PoleZero
                if args.len() == 6
                    && matches!(args[4].to_ascii_lowercase().as_str(), "vol" | "cur")
                    && matches!(args[5].to_ascii_lowercase().as_str(), "pol" | "zer" | "pz") =>
            {
                Ok(())
            }
            _ => Err(format!(
                "Invalid {} command. Try {}",
                self.names().2,
                self.example()
            )),
        }
    }
    pub fn example(self) -> &'static str {
        match self {
            Self::Noise => ".noise v(out) V1 dec 10 1 1Meg",
            Self::Sensitivity => ".sens v(out)",
            Self::Distortion => ".disto dec 10 1 1Meg",
            Self::Transfer => ".tf v(out) V1",
            Self::PoleZero => ".pz in 0 out 0 vol pz",
        }
    }
}

// ngspice calls the sole vector "all" in print output. The display
// preceding it retains the actual name, including whether it is a zero.
pub fn roots(data: &str) -> Vec<(String, f64)> {
    let mut values = Vec::new();
    let mut single = None;
    for line in data.lines() {
        let line = line.trim();
        if let Some((key, _)) = line.split_once(" :") {
            single = Some(key.trim());
        }
        let Some((name, value)) = line.split_once(" = ") else {
            continue;
        };
        let name = if name == "all" {
            single.unwrap_or("root")
        } else {
            name
        };
        if !name.starts_with("pole(") && !name.starts_with("zero(") && name != "root" {
            continue;
        }
        let (real, imag) = value.split_once(',').unwrap_or((value, "0"));
        if let (Ok(re), Ok(im)) = (real.trim().parse::<f64>(), imag.trim().parse::<f64>()) {
            values.push((format!("{name} real"), re));
            values.push((format!("{name} imaginary"), im));
        }
    }
    values
}

#[cfg(test)]
mod tests {
    use super::super::{SpiceSimState, detect_deck_analysis, find_ngspice, run_ngspice};
    use super::*;
    #[test]
    fn spice_batch_analysis_command_workbook_and_results() {
        for invalid in [
            ".tf v(out)",
            ".pz in 0 out 0 vol bad",
            ".sens v(out) ac",
            ".noise v(out) V1 dec 0 1 10",
            ".disto lin 4 1 10 2",
        ] {
            assert!(
                parse_sim_analysis_command(invalid, "").is_err(),
                "{invalid}"
            );
        }
        let base = "Filter\nV1 in 0 1 AC 1 DISTOF1 1\nR1 in out 1k\nR2 out 0 1k\nC1 out 0 1u\n.tran 1u 1m\n.print tran v(out)\n.end\n";
        for kind in [
            Kind::Transfer,
            Kind::PoleZero,
            Kind::Noise,
            Kind::Sensitivity,
            Kind::Distortion,
        ] {
            let mut state = SpiceSimState::default();
            state.load_schematic_deck("filter.kicad_sch".into(), base.into());
            let cmd = kind.example();
            state
                .apply_custom_analysis_command(cmd, "reltol=0.001")
                .unwrap();
            assert_eq!(state.current_analysis_command_parts().0, cmd);
            let deck = state.effective_deck();
            assert!(
                deck.contains(cmd) && !deck.contains(".tran") && !deck.contains(".print tran"),
                "{deck}"
            );
            assert_eq!(
                detect_deck_analysis(&deck),
                Some(super::super::SpiceAnalysis::Batch(kind))
            );
            let mut restored = SpiceSimState::default();
            restored
                .load_workbook_json(&state.save_workbook_json())
                .unwrap();
            assert_eq!(restored.current_analysis_command_parts().0, cmd);
            if find_ngspice().is_err() {
                continue;
            }
            let result = run_ngspice(&deck).unwrap();
            let scalar = |suffix: &str, expected: f64| {
                assert!(
                    result
                        .op_values
                        .iter()
                        .any(|(name, v)| name.ends_with(suffix) && (*v - expected).abs() < 1e-7),
                    "{cmd} {:?}",
                    result.op_values
                );
            };
            match kind {
                Kind::Transfer => scalar("transfer_function", 0.5),
                Kind::PoleZero => scalar("pole(1) real", -2000.0),
                Kind::Sensitivity => scalar(": r1", -0.00025),
                Kind::Noise | Kind::Distortion => assert!(!result.waveforms.is_empty(), "{cmd}"),
            }
        }
    }
}
