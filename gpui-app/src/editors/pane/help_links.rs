//! KiCad's Help menu: its manuals and Getting Started, how to get involved, donating, and reporting a bug.
//! A manual that is installed is opened before the one on the web.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Link {
    GettingStarted,
    /// The manual of the editor in use.
    Manual,
    GetInvolved,
    Donate,
    ReportBug,
}

/// The version of the manuals that describe what is here.
const MANUALS: &str = "10.99";
/// Bugs of this editor are not KiCad's to fix.
const BUGS: &str = "https://github.com/BackplaneWorks/Backplane-eCAD/issues/new";

/// What KiCad calls the manual of an editor.
fn manual(mode: EditorMode) -> &'static str {
    match mode {
        EditorMode::Schematic | EditorMode::Symbol => "eeschema",
        EditorMode::Pcb | EditorMode::Footprint | EditorMode::Viewer3D => "pcbnew",
        EditorMode::Project => "kicad",
    }
}
fn encoded(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => out.push(b as char),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
/// The versions and the kind of machine, and nothing about the person, the project or its files.
fn report(mode: EditorMode) -> String {
    let editor = match mode {
        EditorMode::Schematic => "schematic",
        EditorMode::Pcb => "board",
        EditorMode::Symbol => "symbol",
        EditorMode::Footprint => "footprint",
        EditorMode::Project => "project",
        EditorMode::Viewer3D => "3D",
    };
    format!(
        "**What happened**\n\n\n**What you expected**\n\n\n**Steps to repeat it**\n1. \n\n**Version**\nBackplane-eCAD {}, {} view, {} / {}\n",
        env!("CARGO_PKG_VERSION"),
        editor,
        std::env::consts::OS,
        std::env::consts::ARCH
    )
}
pub(super) fn url(link: Link, mode: EditorMode) -> String {
    let docs = |name: &str| format!("https://go.kicad.org/docs/{MANUALS}/en/{name}/");
    match link {
        Link::GettingStarted => docs("getting_started_in_kicad"),
        Link::Manual => docs(manual(mode)),
        Link::GetInvolved => "https://go.kicad.org/contribute/".into(),
        Link::Donate => "https://go.kicad.org/app-donate".into(),
        Link::ReportBug => format!("{BUGS}?body={}", encoded(&report(mode))),
    }
}
/// Where KiCad's installers put the manuals.
fn installed() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = std::env::var_os("KICAD_DOCS").map(PathBuf::from).into_iter().collect();
    if cfg!(target_os = "macos") {
        roots.push("/Applications/KiCad/KiCad.app/Contents/SharedSupport/help".into());
    } else if cfg!(target_os = "windows") {
        let programs = std::env::var_os("ProgramFiles").map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
        roots.push(programs.join(r"KiCad\10.99\share\doc\kicad\help"));
    } else {
        roots.extend(["/usr/share/doc/kicad/help", "/usr/local/share/doc/kicad/help"].map(PathBuf::from));
    }
    roots
}
/// A manual on this machine: a page of its own, or in its folder, or as PDF.
fn found_in(roots: &[PathBuf], name: &str) -> Option<PathBuf> {
    let files = [format!("{name}/{name}.html"), format!("{name}.html"), format!("{name}/{name}.pdf"), format!("{name}.pdf")];
    roots.iter().flat_map(|r| files.iter().map(move |f| r.join("en").join(f))).find(|f| f.is_file())
}

impl KicadBloodPane {
    pub(super) fn open_help(&mut self, link: Link, cx: &mut Context<Self>) {
        let mode = self.mode();
        let page = match link {
            Link::GettingStarted => Some("getting_started_in_kicad"),
            Link::Manual => Some(manual(mode)),
            _ => None,
        };
        let here = page.and_then(|name| found_in(&installed(), name));
        let url = here.map_or_else(|| url(link, mode), |file| datasheet::path_to_file_url(&file));
        cx.open_url(&url);
        // Whoever has no browser that opens can still copy it. The text of a report would only be in the way.
        self.message = Some(format!("Opened {}", url.split('?').next().unwrap_or(&url)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn the_pages_are_kicads() {
        let at = |link| url(link, EditorMode::Pcb);
        assert_eq!(at(Link::GettingStarted), "https://go.kicad.org/docs/10.99/en/getting_started_in_kicad/");
        assert_eq!(at(Link::Manual), "https://go.kicad.org/docs/10.99/en/pcbnew/");
        assert_eq!(url(Link::Manual, EditorMode::Symbol), "https://go.kicad.org/docs/10.99/en/eeschema/");
        assert_eq!(at(Link::GetInvolved), "https://go.kicad.org/contribute/");
        assert_eq!(at(Link::Donate), "https://go.kicad.org/app-donate");
    }
    #[test]
    fn a_bug_report_has_the_version_and_nothing_of_the_person() {
        let at = url(Link::ReportBug, EditorMode::Schematic);
        let body = at.strip_prefix("https://github.com/BackplaneWorks/Backplane-eCAD/issues/new?body=").unwrap();
        assert!(body.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~%".contains(&b)), "{body}");
        assert!(body.contains(&format!("Backplane-eCAD%20{}%2C%20schematic%20view", env!("CARGO_PKG_VERSION"))));
        for own in ["USER", "USERNAME", "HOME", "HOSTNAME"].iter().filter_map(|k| std::env::var(k).ok()).filter(|v| v.len() > 3) {
            assert!(!report(EditorMode::Pcb).contains(&own), "{own}");
        }
    }
    #[test]
    fn an_installed_manual_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().join("none"), dir.path().to_path_buf()];
        assert_eq!(found_in(&roots, "pcbnew"), None);
        std::fs::create_dir_all(dir.path().join("en/pcbnew")).unwrap();
        let (pdf, page) = (dir.path().join("en/pcbnew.pdf"), dir.path().join("en/pcbnew/pcbnew.html"));
        std::fs::write(&pdf, "").unwrap();
        assert_eq!(found_in(&roots, "pcbnew"), Some(pdf));
        std::fs::write(&page, "").unwrap();
        assert_eq!(found_in(&roots, "pcbnew"), Some(page));
    }
}
