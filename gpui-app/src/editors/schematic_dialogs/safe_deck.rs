//! Compile project data to a closed, single-file deck. Never ask the solver to
//! reopen a validated file or to interpret a project-supplied include path.
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_FILES: usize = 256;
const MAX_DEPTH: usize = 16;

pub(super) fn prepare(deck: &str, project: Option<&Path>) -> Result<String, String> {
    let mut loader = Loader {
        root: project,
        stack: vec![],
        files: 0,
        remaining: MAX_BYTES,
    };
    loader
        .expand(deck, project, None)
        .map_err(|why| format!("SPICE input refused: {why}"))
}

struct Loader<'a> {
    root: Option<&'a Path>,
    stack: Vec<(PathBuf, Option<String>)>,
    files: usize,
    remaining: usize,
}

// A quoted filename can contain spaces. A section selector is a single name.
fn target(rest: &str) -> Result<(&str, Option<&str>), String> {
    let rest = rest.trim();
    let (name, tail) = if let Some(q @ ('\'' | '"')) = rest.chars().next() {
        let (name, tail) = rest[1..].split_once(q).ok_or("unterminated model path")?;
        if !tail.is_empty() && !tail.starts_with(char::is_whitespace) {
            return Err("malformed model path".into());
        }
        (name, tail)
    } else {
        rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
    };
    let tail = tail.trim();
    if name.is_empty()
        || name.contains(['"', '$', '`'])
        || !tail
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return Err("malformed model reference".into());
    }
    Ok((name, (!tail.is_empty()).then_some(tail)))
}

fn local_model(root: &Path, base: &Path, name: &str) -> Result<PathBuf, String> {
    let name = name.replace('\\', "/");
    let bad = || format!("model must be a local file inside the project: {name}");
    if name.starts_with("//") || name.starts_with('~') || name.chars().any(char::is_control) {
        return Err(bad());
    }
    let given = Path::new(&name);
    // Absolute paths normally come from the exporter. The only external
    // exception is KiCad's stock model file in an installed symbol directory.
    let root = if given.is_absolute() && !given.starts_with(root) {
        let folder = given.parent().ok_or_else(bad)?;
        if given.file_name() != Some("Simulation_SPICE.sp".as_ref())
            || !crate::editors::symbol_browser::library_folders("SYMBOL")
                .contains(&folder.to_owned())
        {
            return Err(bad());
        }
        folder
    } else {
        root
    };
    let rel = if given.is_absolute() {
        given.strip_prefix(root).map_err(|_| bad())?
    } else {
        given
    };
    let mut file = if given.is_absolute() { root } else { base }.to_path_buf();
    let rel = rel.to_str().ok_or_else(bad)?;
    if rel.is_empty() {
        return Err(bad());
    }
    for part in rel.split('/') {
        if part == "." {
            continue;
        }
        let upper = part
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        if part.is_empty()
            || part == ".."
            || part.ends_with([' ', '.'])
            || part.contains(':')
            || matches!(
                upper.as_str(),
                "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
            )
            || (upper.starts_with("COM") || upper.starts_with("LPT"))
                && matches!(
                    &upper[3..],
                    "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
        {
            return Err(bad());
        }
        file.push(part);
        let meta =
            fs::symlink_metadata(&file).map_err(|e| format!("cannot read model {name}: {e}"))?;
        if meta.is_symlink() || !(meta.is_file() || meta.is_dir()) {
            return Err(bad());
        }
        #[cfg(windows)]
        if std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0 {
            return Err(bad());
        }
    }
    if !file.is_file()
        || !file
            .canonicalize()
            .map_err(|_| bad())?
            .starts_with(root.canonicalize().map_err(|_| bad())?)
    {
        return Err(bad());
    }
    Ok(file)
}

// Match the runtime's model decoder. Validate and emit the same decoded text.
fn decode_model(bytes: Vec<u8>) -> Result<String, String> {
    if bytes.get(1) == Some(&0) {
        if bytes.len() % 2 != 0 {
            return Err("truncated UTF-16 model".into());
        }
        let words = bytes
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
            .collect::<Vec<_>>();
        return String::from_utf16(&words).map_err(|_| "invalid UTF-16 model".into());
    }
    match String::from_utf8(bytes) {
        Ok(s) => Ok(s),
        Err(e) => {
            const CP1252: [u16; 32] = [
                8364, 129, 8218, 402, 8222, 8230, 8224, 8225, 710, 8240, 352, 8249, 338, 141, 381,
                143, 144, 8216, 8217, 8220, 8221, 8226, 8211, 8212, 732, 8482, 353, 8250, 339, 157,
                382, 376,
            ];
            Ok(e.into_bytes()
                .into_iter()
                .map(|b| match b {
                    128..=159 => char::from_u32(CP1252[(b - 128) as usize] as u32).unwrap(),
                    _ => char::from(b),
                })
                .collect())
        }
    }
}

impl Loader<'_> {
    fn model(
        &mut self,
        base: Option<&Path>,
        name: &str,
        section: Option<&str>,
    ) -> Result<String, String> {
        self.files += 1;
        if self.files > MAX_FILES || self.stack.len() >= MAX_DEPTH {
            return Err("too many or too deeply nested model files".into());
        }
        let file = local_model(
            self.root.ok_or("model requires a project directory")?,
            base.ok_or("missing model directory")?,
            name,
        )?;
        let key = (file.clone(), section.map(str::to_ascii_lowercase));
        if self.stack.contains(&key) {
            return Err(format!("recursive model reference: {name}"));
        }
        let mut bytes = Vec::new();
        fs::File::open(&file)
            .and_then(|f| f.take(self.remaining as u64 + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("cannot read model {name}: {e}"))?;
        if bytes.len() > self.remaining {
            return Err("deck and models exceed 16 MiB".into());
        }
        let decoded = decode_model(bytes)?;
        let text = decoded.trim_start_matches('\u{feff}');
        if text.trim().is_empty() {
            return Err(format!("empty model: {name}"));
        }
        self.stack.push(key);
        let result = self
            .expand(text, file.parent(), section)
            .map_err(|e| format!("{name}: {e}"));
        self.stack.pop();
        result
    }

    fn expand(
        &mut self,
        text: &str,
        base: Option<&Path>,
        section: Option<&str>,
    ) -> Result<String, String> {
        self.remaining = self
            .remaining
            .checked_sub(text.len())
            .ok_or("deck and models exceed 16 MiB")?;
        let mut out = String::new();
        let mut lines = text.lines().peekable();
        if self.stack.is_empty() {
            // The first line is a title. Replace it so a title can never select
            // an interpreter mode. Still report control directives on that line.
            let title = lines.next().unwrap_or("").trim();
            if title.starts_with('.') {
                check_card(title)?;
            }
            out.push_str("Backplane-eCAD circuit\n");
        }
        let mut inside: Option<String> = None;
        let mut found = false;
        while let Some(line) = lines.next() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(['*', ';', '$']) || line.starts_with("//") {
                continue;
            }
            if line.starts_with('+') {
                return Err("orphan continuation".into());
            }
            // Strip comments on each physical line before folding continuations.
            // Preserve leading // on file references for explicit UNC rejection.
            let reference = matches!(
                super::first_spice_token(line).as_deref(),
                Some(".inc" | ".include" | ".lib")
            );
            let mut card = physical_line(line, reference).to_owned();
            while let Some(next) = lines.peek() {
                let next = next.trim();
                if next.is_empty() || next.starts_with(['*', ';']) {
                    lines.next();
                    continue;
                }
                let Some(more) = next.strip_prefix('+') else {
                    break;
                };
                card.push(' ');
                card.push_str(physical_line(more, reference));
                lines.next();
            }
            let (word, rest) = card.split_once(char::is_whitespace).unwrap_or((&card, ""));
            let word = word.to_ascii_lowercase();
            let emit = section.is_none()
                || inside
                    .as_deref()
                    .is_some_and(|n| section.unwrap().eq_ignore_ascii_case(n));
            if word == ".endl" {
                let start = inside.take().ok_or("unexpected .endl")?;
                if !rest.trim().is_empty() && !rest.trim().eq_ignore_ascii_case(&start) {
                    return Err("mismatched .endl".into());
                }
                continue;
            }
            if matches!(word.as_str(), ".inc" | ".include" | ".lib") {
                let (name, selector) = target(rest)?;
                if word != ".lib" && selector.is_some() {
                    return Err("unexpected include argument".into());
                }
                if word == ".lib"
                    && selector.is_none()
                    && section.is_some()
                    && !name.contains(['.', '/', '\\'])
                {
                    if inside.is_some() {
                        return Err("nested library section".into());
                    }
                    inside = Some(name.to_owned());
                    if section.is_some_and(|s| s.eq_ignore_ascii_case(name)) {
                        if found {
                            return Err("duplicate library section".into());
                        }
                        found = true
                    }
                    continue;
                }
                // Validate all cards, open references only in the requested section.
                if emit {
                    out.push_str(&self.model(base, name, selector)?);
                }
            } else {
                if !card.starts_with('.')
                    && !card.as_bytes().first().is_some_and(u8::is_ascii_alphabetic)
                {
                    return Err("expected a device or directive".into());
                }
                check_card(&card)?;
                if emit {
                    out.push_str(&card);
                    out.push('\n')
                }
            }
        }
        if inside.is_some() || (section.is_some() && !found) {
            return Err("missing or unterminated library section".into());
        }
        Ok(out)
    }
}

fn physical_line(line: &str, reference: bool) -> &str {
    if reference {
        line.split(';').next().unwrap_or("").trim()
    } else {
        super::strip_spice_inline_comment(line).trim()
    }
}

// A model selects an implementation in the solver. Accept literal types for
// built-in devices and self-contained code models only. Keep in sync with
// the Backplane-eCAD runtime's data_card policy.
fn check_model(card: &str) -> Result<(), String> {
    const TYPES: &[&str] = &[
        "r",
        "res",
        "c",
        "cap",
        "l",
        "ind",
        "d",
        "npn",
        "pnp",
        "njf",
        "pjf",
        "nmf",
        "pmf",
        "nhfet",
        "phfet",
        "nmos",
        "pmos",
        "vdmos",
        "sw",
        "csw",
        "vswitch",
        "iswitch",
        "urc",
        "ltra",
        "cpl",
        "txl",
        "gain",
        "summer",
        "mult",
        "divide",
        "pwl",
        "aswitch",
        "pswitch",
        "zener",
        "limiter",
        "climit",
        "ilimit",
        "hyst",
        "int",
        "d_dt",
        "delay",
        "slew",
        "sine",
        "square",
        "triangle",
        "oneshot",
        "s_xfer",
        "potentiometer",
        "capacitor",
        "inductor",
        "diode",
        "memristor",
        "cmeter",
        "lmeter",
        "spice2poly",
        "adc_bridge",
        "dac_bridge",
        "bidir_bridge",
        "d_osc",
        "d_pwm",
        "d_buffer",
        "d_inverter",
        "d_and",
        "d_nand",
        "d_or",
        "d_nor",
        "d_xor",
        "d_xnor",
        "d_tristate",
        "d_pullup",
        "d_pulldown",
        "d_dff",
        "d_jkff",
        "d_tff",
        "d_srff",
        "d_dlatch",
        "d_srlatch",
        "d_lut",
        "d_genlut",
        "d_ram",
        "d_fdiv",
        "d_to_real",
        "real_delay",
        "real_gain",
        "real_to_v",
    ];
    let mut fields = card.split_ascii_whitespace();
    let directive = fields.next().unwrap_or("");
    let name = fields.next().unwrap_or("");
    let kind = fields
        .next()
        .unwrap_or("")
        .split('(')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if !directive.eq_ignore_ascii_case(".model")
        || name.is_empty()
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.:+-".contains(&b))
        || !TYPES.contains(&kind.as_str())
    {
        return Err(
            "expected a literal .model name and a supported, self-contained model type".into(),
        );
    }
    Ok(())
}

fn check_card(card: &str) -> Result<(), String> {
    let word = card
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if word == ".model" {
        check_model(card)?;
    }
    if card.contains(['`', '\\'])
        || card.chars().any(|c| c.is_control() && c != '\t')
        || matches!(
            word.as_str(),
            "shell" | "osdi" | "codemodel" | "source" | "pre_osdi" | "pre_codemodel"
        )
        || word.starts_with('.')
            && !matches!(
                word.as_str(),
                ".title"
                    | ".end"
                    | ".model"
                    | ".subckt"
                    | ".ends"
                    | ".param"
                    | ".params"
                    | ".func"
                    | ".global"
                    | ".temp"
                    | ".options"
                    | ".option"
                    | ".ic"
                    | ".nodeset"
                    | ".save"
                    | ".probe"
                    | ".print"
                    | ".plot"
                    | ".meas"
                    | ".measure"
                    | ".op"
                    | ".ac"
                    | ".tran"
                    | ".dc"
                    | ".noise"
                    | ".disto"
                    | ".sens"
                    | ".pz"
                    | ".tf"
                    | ".sp"
                    | ".four"
                    | ".width"
                    | ".if"
                    | ".elseif"
                    | ".else"
                    | ".endif"
                    | ".protect"
                    | ".unprotect"
                    | ".tempcoeff"
                    | ".csparam"
                    | ".defmod"
                    | ".alias"
                    | ".autostop"
            )
    {
        return Err(format!("unsafe or unsupported SPICE card {word}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{
        NgspiceCompatMode, find_ngspice, ngspice_command, run_ngspice_cancellable_with_compat,
    };
    use super::*;

    #[test]
    fn commands_are_refused_before_spawn_in_decks_and_models() {
        let dir = tempfile::tempdir().unwrap();
        let run = |card: &str| {
            let deck = format!("demo\n{card}\n.op\n.end\n");
            let result = run_ngspice_cancellable_with_compat(
                &deck,
                Some(dir.path()),
                NgspiceCompatMode::default(),
                None,
            );
            assert!(
                result.result.is_err() && result.combined_log.starts_with("SPICE input refused:"),
                "{card}: {}",
                result.combined_log
            );
        };
        fs::write(dir.path().join("outer"), " .InC\n+ 'inner model' ; note").unwrap();
        for card in [
            "  .CoNtRoL\nshell\n.endC",
            ".endc",
            "SHELL",
            "source",
            ".osdi",
            "pre_osdi",
            "codemodel",
            "osdi",
            ".codemodel",
            "V1 a 0 `",
            ".control\0",
            ".control\n+ extra",
            ".unknown",
        ] {
            run(card);
            fs::write(dir.path().join("inner model"), card).unwrap();
            run(".include outer");
        }
    }

    #[test]
    fn only_literal_self_contained_models_reach_the_solver() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let reject = |card: &str| {
            let outcome = run_ngspice_cancellable_with_compat(
                &format!("model check\n{card}\n.op\n.end"),
                Some(root),
                NgspiceCompatMode::default(),
                None,
            );
            assert!(
                outcome.result.is_err()
                    && outcome.combined_log.starts_with("SPICE input refused:")
                    && outcome.combined_log.contains("model type"),
                "{card}: {}",
                outcome.combined_log
            );
        };
        for kind in [
            "d_process",
            "d_cosim",
            "d_source",
            "d_state",
            "filesource",
            "table2d",
            "table3d",
            "{type}",
            "unknown",
        ] {
            let card = format!(" .MoDeL m {}()", kind.to_ascii_uppercase());
            reject(&card);
            reject(&format!(".model m\n+ {kind}"));
            fs::write(root.join("part.inc"), &card).unwrap();
            reject(".inc part.inc");
            fs::write(
                root.join("corners.lib"),
                format!(".lib used\n.model x D\n.endl\n.lib other\n{card}\n.endl"),
            )
            .unwrap();
            reject(".lib corners.lib used");
        }
        for bad in [
            ".model",
            ".model name",
            ".model name (D)",
            ".model {name} D",
            ".model name D,",
        ] {
            reject(bad);
        }
        let deck = "valid\n.model 1N4148 D(Is=1n)\n.model gate\n+ d_and (rise_delay=1n)\n.model p VDMOS Pchan\n.end";
        assert!(prepare(deck, Some(root)).is_ok());
    }

    #[test]
    fn models_are_local_regular_files_and_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        fs::create_dir(&root).unwrap();
        fs::write(dir.path().join("other"), ".model d D").unwrap();
        let check = |name: &str| prepare(&format!("demo\n.inc {name}\n.end"), Some(&root));
        for name in [
            "../other",
            "missing",
            "/other",
            "'bad",
            "a b",
            r"\\server\share",
            r"\\?\C:\file",
            r"\\.\NUL",
            "//host/model",
            r"C:\x",
            "NUL.txt",
            "con",
            "x:alt",
            "",
        ] {
            assert!(check(name).is_err(), "{name}");
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.path().join("other"), root.join("link")).unwrap();
            assert!(check("link").is_err());
            std::os::unix::fs::symlink(dir.path(), root.join("folder")).unwrap();
            assert!(check("folder/other").is_err());
        }
        fs::write(root.join("loop"), ".inc loop").unwrap();
        assert!(check("loop").unwrap_err().contains("recursive"));
        for n in 0..=MAX_DEPTH {
            fs::write(root.join(n.to_string()), format!(".inc {}", n + 1)).unwrap();
        }
        assert!(check("0").unwrap_err().contains("deeply"));
        fs::File::create(root.join("big"))
            .unwrap()
            .set_len(MAX_BYTES as u64 + 1)
            .unwrap();
        assert!(check("big").is_err());
        fs::write(root.join("tiny"), ".model x D").unwrap();
        let repeated = format!("demo\n{}", ".inc tiny\n".repeat(MAX_FILES + 1));
        assert!(
            prepare(&repeated, Some(&root))
                .unwrap_err()
                .contains("too many")
        );
        fs::write(root.join("bad"), [0, 1, 2]).unwrap();
        assert!(check("bad").is_err());
    }

    #[test]
    fn stock_and_vendor_models_are_checked_after_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let file = root.join("O'Brien");
        fs::create_dir(&file).unwrap();
        let deck = "Source follower\n.lib \"O'Brien/comp.lib\" TT\n.end";
        let model = file.join("comp.lib");
        let body = ".lib tt\n.lib comp.lib mos_tt\n.endl\n.lib ss\n.inc missing\n.endl\n.lib mos_tt\n.model good D\n.endl";
        let write = |text: &str| {
            fs::write(&model, [&b"* \xb5A \xb0C\n"[..], text.as_bytes()].concat()).unwrap()
        };
        write(body);
        assert!(prepare(deck, Some(root)).unwrap().contains(".model good D"));
        write(&body.replace(".inc missing", ".control"));
        assert!(prepare(deck, Some(root)).is_err());
        write(&body.replace(".model good D", ".lib comp.lib TT"));
        assert!(prepare(deck, Some(root)).unwrap_err().contains("recursive"));
        for folder in crate::editors::symbol_browser::library_folders("SYMBOL") {
            let stock = folder.join("Simulation_SPICE.sp");
            if stock.is_file() {
                let deck = format!("stock\n.include \"{}\"\n.end", stock.display());
                assert!(prepare(&deck, Some(root)).unwrap().contains(".subckt"));
            }
        }
    }

    #[test]
    fn mode_zero_ignores_project_startup_and_solves_a_closed_local_library() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let pro = root.join("test.kicad_pro");
        fs::write(&pro, r#"{"schematic":{"ngspice":{"model_mode":0}}}"#).unwrap();
        let mode = NgspiceCompatMode::from_project_path(&pro);
        assert_eq!(mode.cli_args(), &["-n"]);
        for init in [".spiceinit", "spice.rc", "spinit"] {
            fs::write(root.join(init), "echo UNEXPECTED_INIT_MARKER\nquit\n").unwrap();
        }
        fs::create_dir(root.join("models")).unwrap();
        fs::write(
            root.join("models/outer file"),
            "* comment\n .LiB 'res.lib'\n+ TT ; section\n",
        )
        .unwrap();
        fs::write(root.join("models/res.lib"),".lib ss\n.param value=2k\n.endl ss\n.lib tt\n.subckt load a b\nR1 a b\n+ 1k\n.ends\n.endl tt\n").unwrap();
        let deck = "divider\n.include \"models/outer file\"\nV1 in 0 4\nR1 in out 1k\nX1 out 0 load\n.tran 1u 2u\n.print tran v(out)\n.end\n";
        let flat = prepare(deck, Some(root)).unwrap();
        assert!(
            flat.contains("R1 a b 1k")
                && !flat.contains("2k")
                && !flat.contains(".inc")
                && !flat.contains(".lib")
        );
        assert!(prepare("demo\n.lib models/res.lib missing", Some(root)).is_err());
        if find_ngspice().is_err() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let cmd = ngspice_command(tmp.path()).unwrap();
        assert_eq!(cmd.get_current_dir(), Some(tmp.path()));
        for key in [
            "SPICE_USERINIT_DIR",
            "NGSPICE_INPUT_DIR",
            "HOME",
            "USERPROFILE",
        ] {
            assert!(
                cmd.get_envs()
                    .any(|(k, v)| k == key && v == Some(tmp.path().as_os_str()))
            );
        }
        let result = run_ngspice_cancellable_with_compat(deck, Some(root), mode, None);
        assert!(!result.combined_log.contains("UNEXPECTED_INIT_MARKER"));
        let run = result.result.unwrap();
        assert!((run.waveforms[0].y[0] - 2.0).abs() < 1e-5);
    }
}
