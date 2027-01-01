//! Color themes for the native GPUI KiCad editor.
//!
//! Surface tokens follow Backplane's square-corner desktop palette (`NIGHT` / `DAYLIGHT` / `style.css`),
//! paired with standard KiCad 9/10 PCB copper, silkscreen, fab, courtyard, and schematic layer colors.

use std::path::{Path, PathBuf};

use gpui::{Rgba, rgb, rgba};

/// One of the files with what the person has chosen.
pub(crate) fn settings_file(name: &str) -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let base = if cfg!(target_os = "windows") {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_CONFIG_HOME").or_else(|| Some(var("HOME")?.join(".config")))
    };
    Some(base?.join("kicad-blood").join(name))
}

/// Built-in UI + canvas theme presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemePreset {
    #[default]
    BackplaneDark,
    KicadDefaultDark,
    BackplaneLight,
    /// Backplane Studio dark canvas (`assets/kicad/colors/backplane-studio.json`).
    BackplaneStudio,
    /// American Embedded Dark canvas (`assets/kicad/colors/american-embedded-dark.json`).
    AmericanEmbeddedDark,
}

impl ThemePreset {
    pub fn label(self) -> &'static str {
        match self {
            Self::BackplaneDark => "Backplane Dark",
            Self::KicadDefaultDark => "KiCad Dark",
            Self::BackplaneLight => "Backplane Light",
            Self::BackplaneStudio => "Backplane Studio",
            Self::AmericanEmbeddedDark => "American Embedded Dark",
        }
    }

    pub const ALL: [Self; 3] = [Self::BackplaneDark, Self::BackplaneLight, Self::KicadDefaultDark];

    fn key(self) -> &'static str {
        match self {
            Self::BackplaneDark => "dark",
            Self::KicadDefaultDark => "kicad-dark",
            Self::BackplaneLight => "light",
            Self::BackplaneStudio => "studio",
            Self::AmericanEmbeddedDark => "ae-dark",
        }
    }
    fn from_key(key: &str) -> Option<Self> {
        match key.trim() {
            "dark" => Some(Self::BackplaneDark),
            "kicad-dark" => Some(Self::KicadDefaultDark),
            "light" => Some(Self::BackplaneLight),
            "studio" => Some(Self::BackplaneStudio),
            "ae-dark" => Some(Self::AmericanEmbeddedDark),
            _ => None,
        }
    }
    /// The one after this, round and round.
    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }
    /// Where the person's choice is kept.
    fn file() -> Option<PathBuf> {
        settings_file("theme")
    }
    fn read(file: &Path) -> Option<Self> {
        Self::from_key(&std::fs::read_to_string(file).ok()?)
    }
    fn write(self, file: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(file.parent().unwrap_or(Path::new(".")))?;
        std::fs::write(file, self.key())
    }
    /// The next start begins with this one.
    pub fn remember(self) -> Result<(), String> {
        let file = Self::file().ok_or("There is no settings folder")?;
        self.write(&file).map_err(|e| format!("{}: {e}", file.display()))
    }

    pub fn is_light(self) -> bool {
        matches!(self, Self::BackplaneLight)
    }
}

/// Complete surface and semantic palette for editor chrome and panels.
#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub preset: ThemePreset,
    pub canvas_preset: ThemePreset,
    pub bg: u32,
    pub panel: u32,
    pub raise: u32,
    pub hover: u32,
    pub active: u32,
    pub line: u32,
    pub rule: u32,
    pub text: u32,
    pub dim: u32,
    pub faint: u32,
    pub accent: u32,
    pub on_accent: u32,
    pub canvas_bg: u32,
    pub danger: u32,
    pub warn: u32,
    pub ok: u32,
    pub info: u32,
}

impl Theme {
    pub fn from_preset(preset: ThemePreset) -> Self {
        match preset {
            ThemePreset::BackplaneDark => Self {
                preset,
                canvas_preset: preset,
                bg: 0x111820,
                panel: 0x19232e,
                raise: 0x20303b,
                hover: 0x273947,
                active: 0x2b4554,
                line: 0x34404e,
                rule: 0x425263,
                text: 0xf1f5fa,
                dim: 0xafbdcc,
                faint: 0x899eaf,
                accent: 0x76e0c3,
                on_accent: 0x0f2826,
                canvas_bg: 0x0b1016,
                danger: 0xf87171,
                warn: 0xfbbf24,
                ok: 0x4ade80,
                info: 0x60a5fa,
            },
            ThemePreset::KicadDefaultDark => Self {
                preset,
                canvas_preset: preset,
                bg: 0x18181b,
                panel: 0x202024,
                raise: 0x2a2a30,
                hover: 0x33333b,
                active: 0x3a3a46,
                line: 0x3f3f48,
                rule: 0x52525b,
                text: 0xf4f4f5,
                dim: 0xb8b8c2,
                faint: 0x8e8e99,
                accent: 0x38bdf8,
                on_accent: 0x091822,
                canvas_bg: 0x000000,
                danger: 0xff453a,
                warn: 0xffd60a,
                ok: 0x30d158,
                info: 0x64d2ff,
            },
            ThemePreset::BackplaneLight => Self {
                preset,
                canvas_preset: preset,
                bg: 0xf3f6f7,
                panel: 0xffffff,
                raise: 0xe6efef,
                hover: 0xdbe7e8,
                active: 0xcbe0e1,
                line: 0xcbd6db,
                rule: 0xb7c9cd,
                text: 0x1d3440,
                dim: 0x49606d,
                faint: 0x5c7079,
                accent: 0x066454,
                on_accent: 0xffffff,
                canvas_bg: 0xfafbfb,
                danger: 0xdc2626,
                warn: 0xd97706,
                ok: 0x16a34a,
                info: 0x2563eb,
            },
            ThemePreset::BackplaneStudio => Self {
                preset,
                canvas_preset: preset,
                bg: 0x0d0e10,
                panel: 0x0d0e10,
                raise: 0x181a1d,
                hover: 0x22252a,
                active: 0x2c3037,
                line: 0x25272c,
                rule: 0x15171a,
                text: 0xecedee,
                dim: 0xa6aab0,
                faint: 0x8a8f98,
                accent: 0xff6a00,
                on_accent: 0x190800,
                canvas_bg: 0x08090b,
                danger: 0xff4a42,
                warn: 0xffc233,
                ok: 0x5cce82,
                info: 0x5994dc,
            },
            ThemePreset::AmericanEmbeddedDark => Self {
                preset,
                canvas_preset: preset,
                bg: 0x18181b,
                panel: 0x1e1e22,
                raise: 0x27272d,
                hover: 0x303038,
                active: 0x383844,
                line: 0x3f3f48,
                rule: 0x52525b,
                text: 0xf4f4f5,
                dim: 0xb8b8c2,
                faint: 0x8e8e99,
                accent: 0xe07a5f,
                on_accent: 0x1a0d09,
                canvas_bg: 0x1e1e1e,
                danger: 0xe07a5f,
                warn: 0xd4a574,
                ok: 0x8fbcbb,
                info: 0x7eb8da,
            },
        }
    }

    /// Chrome/toolbar polarity from `chrome`, with canvas background & light-mode recoloring from `canvas`.
    pub fn with_canvas(chrome: ThemePreset, canvas: ThemePreset) -> Self {
        let mut t = Self::from_preset(chrome);
        let c = Self::from_preset(canvas);
        t.canvas_preset = canvas;
        t.canvas_bg = c.canvas_bg;
        t
    }

    pub fn canvas_is_light(&self) -> bool {
        self.canvas_preset.is_light()
    }

    pub fn bg(&self) -> Rgba {
        rgb(self.bg)
    }
    pub fn panel(&self) -> Rgba {
        rgb(self.panel)
    }
    pub fn raise(&self) -> Rgba {
        rgb(self.raise)
    }
    pub fn hover(&self) -> Rgba {
        rgb(self.hover)
    }
    pub fn active(&self) -> Rgba {
        rgb(self.active)
    }
    pub fn line(&self) -> Rgba {
        rgb(self.line)
    }
    pub fn rule(&self) -> Rgba {
        rgb(self.rule)
    }
    pub fn text(&self) -> Rgba {
        rgb(self.text)
    }
    pub fn dim(&self) -> Rgba {
        rgb(self.dim)
    }
    pub fn faint(&self) -> Rgba {
        rgb(self.faint)
    }
    pub fn accent(&self) -> Rgba {
        rgb(self.accent)
    }
    pub fn on_accent(&self) -> Rgba {
        rgb(self.on_accent)
    }
    pub fn canvas_bg(&self) -> Rgba {
        rgb(self.canvas_bg)
    }
    pub fn danger(&self) -> Rgba {
        rgb(self.danger)
    }
    pub fn warn(&self) -> Rgba {
        rgb(self.warn)
    }
    pub fn ok(&self) -> Rgba {
        rgb(self.ok)
    }
    pub fn info(&self) -> Rgba {
        rgb(self.info)
    }

    /// Return a semi-transparent backdrop for modal overlays (e.g. Command Palette).
    pub fn overlay_backdrop(&self) -> Rgba {
        if self.preset.is_light() {
            rgba(0x1d344048)
        } else {
            rgba(0x05080cb8)
        }
    }
}

impl Default for Theme {
    fn default() -> Self {
        // Tests look the same whatever the person at this machine prefers.
        let kept = || if cfg!(test) { None } else { ThemePreset::read(&ThemePreset::file()?) };
        let asked = std::env::var("KICAD_BLOOD_THEME").ok().and_then(|k| ThemePreset::from_key(&k));
        Self::from_preset(asked.or_else(kept).unwrap_or_default())
    }
}

/// Standard KiCad 9/10 PCB & schematic layer color as `0xRRGGBB`.
pub fn layer_color_u32(layer: &str) -> u32 {
    match layer {
        "F.Cu" => 0xc83434,
        "B.Cu" => 0x4d7fc4,
        "In1.Cu" => 0xc2c200,
        "In2.Cu" => 0xc200c2,
        "In3.Cu" => 0x00c2c2,
        "In4.Cu" => 0x4dc44d,
        "In5.Cu" => 0xd9822b,
        "In6.Cu" => 0x8f6ed5,
        "F.SilkS" | "F.Silkscreen" => 0xf2eda1,
        "B.SilkS" | "B.Silkscreen" => 0xe8b2a7,
        "F.Fab" => 0xafafaf,
        "B.Fab" => 0x585d84,
        "F.CrtYd" | "F.Courtyard" => 0xff26e2,
        "B.CrtYd" | "B.Courtyard" => 0x26e9ff,
        "F.Mask" => 0xd864ff,
        "B.Mask" => 0x02ffee,
        "F.Paste" => 0xb4a09a,
        "B.Paste" => 0x00c2c2,
        "F.Adhes" | "F.Adhesive" => 0x3b6cb7,
        "B.Adhes" | "B.Adhesive" => 0x2e8b57,
        "Edge.Cuts" => 0xd0d2cd,
        "Margin" => 0xd864ff,
        "Via stitching" => 0x4dccb2,
        "Dwgs.User" | "User.Drawings" => 0xc2c2c2,
        "Cmts.User" | "User.Comments" => 0x4a88b8,
        "Eco1.User" | "User.Eco1" => 0x5cb85c,
        "Eco2.User" | "User.Eco2" => 0xd9a05b,
        // Schematic logical layers
        "Wires" => 0x22c55e,
        "Buses" => 0x3b82f6,
        "Symbols" => 0xe05252,
        "Labels" => 0xf1f5fa,
        "Power" => 0xf59e0b,
        "Sheets" => 0xc084fc,
        "Notes" => 0x94a3b8,
        _ if layer.starts_with("In") && layer.ends_with(".Cu") => 0xa3a300,
        _ => 0x9ca3af,
    }
}

/// Standard KiCad layer color as a GPUI `Rgba`.
pub fn layer_color(layer: &str) -> Rgba {
    rgb(layer_color_u32(layer))
}

/// Layer color as `0xRRGGBB` for a specific canvas theme preset.
/// `BackplaneStudio` matches `assets/kicad/colors/backplane-studio.json`,
/// `AmericanEmbeddedDark` matches `assets/kicad/colors/american-embedded-dark.json`.
pub fn layer_color_for_preset(preset: ThemePreset, layer: &str) -> u32 {
    match preset {
        ThemePreset::BackplaneStudio => match layer {
            "F.Cu" => 0xc4302e,
            "B.Cu" => 0x2f66c2,
            "In1.Cu" => 0x4c9a50,
            "In2.Cu" => 0xb8792a,
            "In3.Cu" => 0x2f9494,
            "In4.Cu" => 0xa84c78,
            "In5.Cu" => 0x7a68b8,
            "In6.Cu" => 0x2a86a8,
            "In7.Cu" => 0xd6c43c,
            "In8.Cu" => 0xb468d6,
            "F.SilkS" | "F.Silkscreen" => 0xefe5be,
            "B.SilkS" | "B.Silkscreen" => 0xc9a294,
            "F.Fab" => 0x565b67,
            "B.Fab" => 0x434a62,
            "F.CrtYd" | "F.Courtyard" => 0x6a4a70,
            "B.CrtYd" | "B.Courtyard" => 0x3f6470,
            "F.Mask" => 0xa050b4,
            "B.Mask" => 0x2a9c94,
            "F.Paste" => 0x8f8078,
            "B.Paste" => 0x3f8484,
            "F.Adhes" | "F.Adhesive" => 0x7a3a7c,
            "B.Adhes" | "B.Adhesive" => 0x3c4690,
            "Edge.Cuts" => 0xdee0dc,
            "Margin" => 0x6a4a70,
            "Dwgs.User" | "User.Drawings" => 0xbabcc2,
            "Cmts.User" | "User.Comments" => 0x5994dc,
            "Eco1.User" | "User.Eco1" => 0x96d0c0,
            "Eco2.User" | "User.Eco2" => 0xd8c852,
            // Schematic logical layers (backplane-studio.json)
            "Wires" | "Junctions" => 0x5cce82,
            "Buses" => 0x5498ec,
            "Symbols" | "Symbol bodies" | "Pins" => 0xff802c,
            "Labels" | "Pin names" => 0xdee0e4,
            "Global labels" => 0x78b0f6,
            "Hierarchical labels" | "Power" => 0xecbe5a,
            "References" => 0xecedee,
            "Values" | "Sheets" => 0x84c8c4,
            "Fields" | "Pin numbers" => 0xa3a7ad,
            "No connects" => 0x99e1ff,
            "Notes" => 0xc8ba96,
            _ => layer_color_u32(layer),
        },
        ThemePreset::AmericanEmbeddedDark => match layer {
            "F.Cu" => 0xe07a5f,
            "B.Cu" => 0x7eb8da,
            "In1.Cu" => 0x8fbcbb,
            "In2.Cu" => 0xd4a574,
            "In3.Cu" => 0xa0c8c8,
            "In4.Cu" => 0x8cc8c8,
            "In5.Cu" => 0xc88cc8,
            "In6.Cu" => 0xb48cb4,
            "F.SilkS" | "F.Silkscreen" => 0xdcdcdc,
            "B.SilkS" | "B.Silkscreen" => 0x8fbcbb,
            "F.Fab" => 0xdcb4aa,
            "B.Fab" => 0x96a0aa,
            "F.CrtYd" | "F.Courtyard" => 0xc8c8c8,
            "B.CrtYd" | "B.Courtyard" => 0x8fbcbb,
            "F.Mask" => 0xe07a5f,
            "B.Mask" => 0x7eb8da,
            "F.Paste" => 0xdca08c,
            "B.Paste" => 0x8fbcbb,
            "F.Adhes" | "F.Adhesive" => 0xe07a5f,
            "B.Adhes" | "B.Adhesive" => 0x7eb8da,
            "Edge.Cuts" => 0xc9a57c,
            "Margin" => 0xe07a5f,
            "Dwgs.User" | "User.Drawings" => 0xc8c8c8,
            "Cmts.User" | "User.Comments" => 0xd4a574,
            "Eco1.User" | "User.Eco1" => 0x8fbcbb,
            "Eco2.User" | "User.Eco2" => 0xd4a574,
            // Schematic logical layers (american-embedded-dark.json)
            "Wires" | "Junctions" | "Values" | "Sheets" | "Fields" => 0x8fbcbb,
            "Buses" | "Global labels" => 0x7eb8da,
            "Symbols" | "Symbol bodies" | "Pins" | "Pin numbers" => 0xe07a5f,
            "Labels" | "Pin names" | "References" => 0xc8c8c8,
            "Hierarchical labels" | "Power" | "Notes" => 0xd4a574,
            "No connects" => 0x99e1ff,
            _ => layer_color_u32(layer),
        },
        _ => layer_color_u32(layer),
    }
}

/// Optional preset overrides for `(via_through_rgba, pad_through_hole_rgba, grid_dot_rgba, grid_line_rgba)`.
pub fn special_colors(preset: ThemePreset) -> (Option<u32>, Option<u32>, Option<u32>, Option<u32>) {
    match preset {
        ThemePreset::BackplaneStudio => (
            Some(0xecececff),
            Some(0xecb028ff),
            Some(0x2a2c31ff),
            Some(0x1b1d22ff),
        ),
        ThemePreset::AmericanEmbeddedDark => (
            Some(0xc8c8c8ff),
            Some(0x8fbcbbff),
            Some(0x323232ff),
            Some(0x262626ff),
        ),
        ThemePreset::BackplaneLight => (
            Some(0x70747aff),
            Some(0x9a7014ff),
            None,
            None,
        ),
        ThemePreset::BackplaneDark | ThemePreset::KicadDefaultDark => (None, None, None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn studio_and_ae_dark_presets_expose_board_and_special_colors() {
        assert_eq!(Theme::from_preset(ThemePreset::BackplaneStudio).canvas_bg, 0x08090b);
        assert_eq!(layer_color_for_preset(ThemePreset::BackplaneStudio, "F.Cu"), 0xc4302e);
        assert_eq!(layer_color_for_preset(ThemePreset::BackplaneStudio, "In1.Cu"), 0x4c9a50);
        assert_eq!(layer_color_for_preset(ThemePreset::BackplaneStudio, "In2.Cu"), 0xb8792a);
        assert_eq!(special_colors(ThemePreset::BackplaneStudio).0, Some(0xecececff));
        assert_eq!(special_colors(ThemePreset::BackplaneStudio).1, Some(0xecb028ff));
        assert_eq!(Theme::from_preset(ThemePreset::AmericanEmbeddedDark).canvas_bg, 0x1e1e1e);
        assert_eq!(layer_color_for_preset(ThemePreset::AmericanEmbeddedDark, "F.Cu"), 0xe07a5f);
        assert_eq!(special_colors(ThemePreset::BackplaneDark), (None, None, None, None));
    }

    #[test]
    fn the_chosen_theme_is_kept() {
        let file = std::env::temp_dir().join(format!("blood-theme-{}", std::process::id())).join("deep/theme");
        assert_eq!(ThemePreset::read(&file), None);
        for preset in ThemePreset::ALL {
            preset.write(&file).unwrap();
            assert_eq!(ThemePreset::read(&file), Some(preset));
        }
        assert_eq!(ThemePreset::BackplaneDark.next().next().next(), ThemePreset::BackplaneDark);
        std::fs::remove_dir_all(file.ancestors().nth(2).unwrap()).unwrap();
    }

    #[test]
    fn with_canvas_splits_chrome_and_canvas_polarity() {
        let split = Theme::with_canvas(ThemePreset::BackplaneDark, ThemePreset::BackplaneLight);
        assert!(!split.preset.is_light());
        assert!(split.canvas_is_light());
        assert_eq!(split.bg, Theme::from_preset(ThemePreset::BackplaneDark).bg);
        assert_eq!(split.canvas_bg, Theme::from_preset(ThemePreset::BackplaneLight).canvas_bg);

        let rev = Theme::with_canvas(ThemePreset::BackplaneLight, ThemePreset::BackplaneDark);
        assert!(rev.preset.is_light());
        assert!(!rev.canvas_is_light());
        assert_eq!(rev.bg, Theme::from_preset(ThemePreset::BackplaneLight).bg);
        assert_eq!(rev.canvas_bg, Theme::from_preset(ThemePreset::BackplaneDark).canvas_bg);
    }

    fn rel_luminance(c: u32) -> f64 {
        let ch = |shift: u32| {
            let v = ((c >> shift) & 0xff) as f64 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let la = rel_luminance(a);
        let lb = rel_luminance(b);
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    #[test]
    fn theme_presets_meet_wcag_aa_contrast() {
        for preset in [
            ThemePreset::BackplaneDark,
            ThemePreset::KicadDefaultDark,
            ThemePreset::BackplaneLight,
        ] {
            let t = Theme::from_preset(preset);
            for bg in [t.bg, t.panel, t.raise] {
                assert!(
                    contrast(bg, t.text) >= 4.5,
                    "{:?} text contrast too low",
                    preset
                );
                assert!(
                    contrast(bg, t.dim) >= 4.5,
                    "{:?} dim contrast too low",
                    preset
                );
            }
            assert!(
                contrast(t.accent, t.on_accent) >= 4.5,
                "{:?} accent contrast too low",
                preset
            );
        }
    }

    #[test]
    fn standard_kicad_layer_colors_are_distinct() {
        assert_ne!(layer_color_u32("F.Cu"), layer_color_u32("B.Cu"));
        assert_ne!(layer_color_u32("F.SilkS"), layer_color_u32("F.Cu"));
        assert_eq!(layer_color_u32("F.SilkS"), layer_color_u32("F.Silkscreen"));
        assert_eq!(layer_color_u32("F.CrtYd"), layer_color_u32("F.Courtyard"));
        assert_eq!(layer_color_u32("In12.Cu"), 0xa3a300);
    }
}
