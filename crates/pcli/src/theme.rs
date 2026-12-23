// Engineered by uncoalesced
//! Themes (6 built-ins incl. Sandy Shores light mode + custom 5-hex themes),
//! 7x12 Peridot CLI gem (terminal screen inside the faceted hexagon), and uncoalesced mosaic mark.

use crate::home;
use std::fmt;
use std::fs;
use std::path::PathBuf;

pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";

pub const GEM_CORE_COL_OFFSET: i16 = 6;
pub const GEM_CORE_ROW_OFFSET: i16 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum AnsiColor {
    Static(&'static str),
    Rgb(u8, u8, u8),
}

impl fmt::Display for AnsiColor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            AnsiColor::Static(s) => f.write_str(s),
            AnsiColor::Rgb(r, g, b) => write!(f, "\x1b[38;2;{r};{g};{b}m"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeKind {
    Peridot,
    Uncoalesced,
    Obsidian,
    Amber,
    Phosphor,
    SandyShores,
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub accent: AnsiColor,
    pub secondary: AnsiColor,
    pub text: AnsiColor,
    pub muted: AnsiColor,
    pub error: AnsiColor,
    pub facet_light: AnsiColor,
    pub facet_mid: AnsiColor,
    pub facet_dark: AnsiColor,
    pub mosaic_ring: [AnsiColor; 4],
    pub reset: &'static str,
    pub bold: &'static str,
    pub is_light: bool,
}

impl Palette {
    pub const fn plain() -> Self {
        let e = AnsiColor::Static("");
        Self {
            accent: e,
            secondary: e,
            text: e,
            muted: e,
            error: e,
            facet_light: e,
            facet_mid: e,
            facet_dark: e,
            mosaic_ring: [e, e, e, e],
            reset: "",
            bold: "",
            is_light: false,
        }
    }
}

/// 5-hex user-defined theme saved to `~/.prdt/themes/<name>.toml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomTheme {
    pub name: String,
    pub accent: String,
    pub secondary: String,
    pub text: String,
    pub muted: String,
    pub error: String,
}

pub fn parse_hex_rgb(input: &str) -> Result<(u8, u8, u8), String> {
    let s = input.trim().trim_start_matches('#');
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("invalid hex color '{input}' (expected #RRGGBB)"));
    }
    let r = u8::from_str_radix(&s[0..2], 16).map_err(|e| e.to_string())?;
    let g = u8::from_str_radix(&s[2..4], 16).map_err(|e| e.to_string())?;
    let b = u8::from_str_radix(&s[4..6], 16).map_err(|e| e.to_string())?;
    Ok((r, g, b))
}

fn sanitize_theme_name(name: &str) -> Result<String, String> {
    let n = name.trim().to_ascii_lowercase();
    if n.is_empty() || n.len() > 40 {
        return Err("theme name must be 1..=40 characters".into());
    }
    if !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err("theme name may only contain letters, digits, '-' or '_'".into());
    }
    Ok(n)
}

fn custom_theme_path(name: &str) -> Result<PathBuf, String> {
    let safe = sanitize_theme_name(name)?;
    Ok(home::themes_dir().join(format!("{safe}.toml")))
}

fn scale_rgb(rgb: (u8, u8, u8), factor: f32) -> (u8, u8, u8) {
    let ch = |v: u8| ((v as f32 * factor).clamp(0.0, 255.0)) as u8;
    (ch(rgb.0), ch(rgb.1), ch(rgb.2))
}

impl CustomTheme {
    pub fn to_palette(&self) -> Result<Palette, String> {
        let acc = parse_hex_rgb(&self.accent)?;
        let sec = parse_hex_rgb(&self.secondary)?;
        let txt = parse_hex_rgb(&self.text)?;
        let mut_c = parse_hex_rgb(&self.muted)?;
        let err = parse_hex_rgb(&self.error)?;
        let luma = 0.299 * (txt.0 as f32) + 0.587 * (txt.1 as f32) + 0.114 * (txt.2 as f32);
        let fl = scale_rgb(acc, 1.15);
        let fd = scale_rgb(acc, 0.58);
        Ok(Palette {
            accent: AnsiColor::Rgb(acc.0, acc.1, acc.2),
            secondary: AnsiColor::Rgb(sec.0, sec.1, sec.2),
            text: AnsiColor::Rgb(txt.0, txt.1, txt.2),
            muted: AnsiColor::Rgb(mut_c.0, mut_c.1, mut_c.2),
            error: AnsiColor::Rgb(err.0, err.1, err.2),
            facet_light: AnsiColor::Rgb(fl.0, fl.1, fl.2),
            facet_mid: AnsiColor::Rgb(acc.0, acc.1, acc.2),
            facet_dark: AnsiColor::Rgb(fd.0, fd.1, fd.2),
            mosaic_ring: [
                AnsiColor::Rgb(acc.0, acc.1, acc.2),
                AnsiColor::Rgb(sec.0, sec.1, sec.2),
                AnsiColor::Rgb(err.0, err.1, err.2),
                AnsiColor::Rgb(mut_c.0, mut_c.1, mut_c.2),
            ],
            reset: RESET,
            bold: BOLD,
            is_light: luma < 110.0,
        })
    }

    pub fn to_toml(&self) -> String {
        format!(
            "name = \"{}\"\naccent = \"{}\"\nsecondary = \"{}\"\ntext = \"{}\"\nmuted = \"{}\"\nerror = \"{}\"\n",
            self.name, self.accent, self.secondary, self.text, self.muted, self.error
        )
    }

    pub fn from_toml(name: &str, raw: &str) -> Result<Self, String> {
        let mut accent = String::new();
        let mut secondary = String::new();
        let mut text = String::new();
        let mut muted = String::new();
        let mut error = String::new();
        for line in raw.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
                match k.trim() {
                    "accent" => accent = val,
                    "secondary" => secondary = val,
                    "text" => text = val,
                    "muted" => muted = val,
                    "error" => error = val,
                    _ => {}
                }
            }
        }
        let ct = Self {
            name: sanitize_theme_name(name)?,
            accent,
            secondary,
            text,
            muted,
            error,
        };
        let _ = ct.to_palette()?;
        Ok(ct)
    }
}

pub fn save_custom_theme(ct: &CustomTheme) -> Result<PathBuf, String> {
    let _ = ct.to_palette()?;
    let path = custom_theme_path(&ct.name)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create themes dir: {e}"))?;
    }
    fs::write(&path, ct.to_toml()).map_err(|e| format!("write theme {}: {e}", path.display()))?;
    Ok(path)
}

pub fn load_custom_theme(name: &str) -> Option<CustomTheme> {
    let path = custom_theme_path(name).ok()?;
    let raw = fs::read_to_string(path).ok()?;
    CustomTheme::from_toml(name, &raw).ok()
}

pub fn list_custom_themes() -> Vec<String> {
    let Ok(entries) = fs::read_dir(home::themes_dir()) else {
        return Vec::new();
    };
    let mut names = Vec::new();
    for ent in entries.flatten() {
        let p = ent.path();
        if p.extension().and_then(|e| e.to_str()) == Some("toml") {
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                names.push(stem.to_string());
            }
        }
    }
    names.sort();
    names
}

/// Resolve either a built-in theme name or a saved custom theme under `~/.prdt/themes/`.
pub fn resolve_active_palette(name: &str) -> Option<(String, Palette)> {
    if color_disabled() {
        if let Some(tk) = ThemeKind::from_name(name) {
            return Some((tk.name().to_string(), Palette::plain()));
        }
        if let Some(ct) = load_custom_theme(name) {
            return Some((ct.name, Palette::plain()));
        }
        return None;
    }
    if let Some(tk) = ThemeKind::from_name(name) {
        return Some((tk.name().to_string(), tk.palette()));
    }
    let ct = load_custom_theme(name)?;
    let pal = ct.to_palette().ok()?;
    Some((ct.name, pal))
}

/// Interactive 5-hex custom theme builder (`/theme custom` / `peridot theme custom`).
/// Prompts for accent, secondary, text, muted, error, then saves locally under `~/.prdt/themes/<name>.toml`.
pub fn prompt_custom_theme() -> Result<(CustomTheme, Palette, PathBuf), String> {
    use std::io::{self, Write};
    let ask = |label: &str, default: &str| -> Result<String, String> {
        loop {
            print!("  {label} [{default}]: ");
            let _ = io::stdout().flush();
            let mut buf = String::new();
            let n = io::stdin().read_line(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                return Err("cancelled".into());
            }
            let val = buf.trim();
            let chosen = if val.is_empty() { default } else { val };
            if parse_hex_rgb(chosen).is_ok() {
                let norm = if chosen.starts_with('#') {
                    chosen.to_ascii_uppercase()
                } else {
                    format!("#{}", chosen.to_ascii_uppercase())
                };
                return Ok(norm);
            }
            println!("    invalid hex color '{chosen}' (expected #RRGGBB)");
        }
    };
    println!("Custom Theme Builder (5 hex fields, saved locally in ~/.prdt/themes/)");
    let accent = ask("1/5 accent", "#00FF19")?;
    let secondary = ask("2/5 secondary", "#8C87C9")?;
    let text = ask("3/5 text", "#EFF9F0")?;
    let muted = ask("4/5 muted", "#A18276")?;
    let error = ask("5/5 error", "#EF2D56")?;
    let name = loop {
        print!("  Theme name (letters, digits, '-', '_'): ");
        let _ = io::stdout().flush();
        let mut buf = String::new();
        let n = io::stdin().read_line(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            return Err("cancelled".into());
        }
        match sanitize_theme_name(&buf) {
            Ok(safe) => break safe,
            Err(e) => println!("    {e}"),
        }
    };
    let ct = CustomTheme {
        name,
        accent,
        secondary,
        text,
        muted,
        error,
    };
    let pal = ct.to_palette()?;
    let path = save_custom_theme(&ct)?;
    Ok((ct, pal, path))
}

pub fn color_disabled_from(no_color: Option<&str>, term: Option<&str>) -> bool {
    no_color.is_some_and(|v| !v.is_empty())
        || term.is_some_and(|t| t.trim().eq_ignore_ascii_case("dumb"))
}

pub fn color_disabled() -> bool {
    let nc = std::env::var("NO_COLOR").ok();
    let term = std::env::var("TERM").ok();
    color_disabled_from(nc.as_deref(), term.as_deref())
}

fn env_flag_truthy(val: Option<&str>) -> bool {
    val.is_some_and(|v| {
        let t = v.trim();
        !t.is_empty() && t != "0" && !t.eq_ignore_ascii_case("false")
    })
}

pub fn reduced_motion_from(
    no_blink: Option<&str>,
    reduce_motion: Option<&str>,
    cfg: &std::collections::BTreeMap<String, String>,
) -> bool {
    if env_flag_truthy(no_blink) || env_flag_truthy(reduce_motion) {
        return true;
    }
    if cfg
        .get("ui.reduced_motion")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("true") || v.trim() == "1")
    {
        return true;
    }
    if cfg
        .get("ui.blink")
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("false") || v.trim() == "0")
    {
        return true;
    }
    false
}

pub fn reduced_motion(cfg: &std::collections::BTreeMap<String, String>) -> bool {
    let nb = std::env::var("PERIDOT_NO_BLINK").ok();
    let rm = std::env::var("REDUCE_MOTION").ok();
    reduced_motion_from(nb.as_deref(), rm.as_deref(), cfg)
}

impl ThemeKind {
    pub fn all() -> &'static [ThemeKind] {
        &[
            ThemeKind::Peridot,
            ThemeKind::Uncoalesced,
            ThemeKind::Obsidian,
            ThemeKind::Amber,
            ThemeKind::Phosphor,
            ThemeKind::SandyShores,
        ]
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "peridot" => Some(ThemeKind::Peridot),
            "uncoalesced" | "mosaic" => Some(ThemeKind::Uncoalesced),
            "obsidian" => Some(ThemeKind::Obsidian),
            "amber" => Some(ThemeKind::Amber),
            "phosphor" => Some(ThemeKind::Phosphor),
            "sandy-shores" | "sandy_shores" | "sandyshores" | "sandy" | "light" => Some(ThemeKind::SandyShores),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ThemeKind::Peridot => "peridot",
            ThemeKind::Uncoalesced => "uncoalesced",
            ThemeKind::Obsidian => "obsidian",
            ThemeKind::Amber => "amber",
            ThemeKind::Phosphor => "phosphor",
            ThemeKind::SandyShores => "sandy-shores",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ThemeKind::Peridot => "v1.3.1 Lime + Dusty Grape + Mint Cream",
            ThemeKind::Uncoalesced => "Full Mosaic palette: Palm Leaf + Sandy Brown + Watermelon + Moss",
            ThemeKind::Obsidian => "Ice Cyan + Violet + Cool Slate",
            ThemeKind::Amber => "Classic CRT Amber + Warm Gold + Copper",
            ThemeKind::Phosphor => "Emerald + Teal + Soft Mint",
            ThemeKind::SandyShores => "Light mode (cream): Deep Moss + Terracotta + Warm Sandstone (uncoalesced)",
        }
    }

    pub fn palette(self) -> Palette {
        use AnsiColor::Static as S;
        match self {
            ThemeKind::Peridot => Palette {
                accent: S("\x1b[38;2;0;255;25m"),
                secondary: S("\x1b[38;2;140;135;201m"),
                text: S("\x1b[38;2;239;249;240m"),
                muted: S("\x1b[38;2;161;130;118m"),
                error: S("\x1b[38;2;239;45;86m"),
                facet_light: S("\x1b[38;2;164;182;143m"),
                facet_mid: S("\x1b[38;2;116;142;84m"),
                facet_dark: S("\x1b[38;2;93;110;72m"),
                mosaic_ring: [
                    S("\x1b[38;2;0;255;25m"),
                    S("\x1b[38;2;140;135;201m"),
                    S("\x1b[38;2;161;130;118m"),
                    S("\x1b[38;2;239;249;240m"),
                ],
                reset: RESET,
                bold: BOLD,
                is_light: false,
            },
            ThemeKind::Uncoalesced => Palette {
                accent: S("\x1b[38;2;241;145;67m"),
                secondary: S("\x1b[38;2;116;142;84m"),
                text: S("\x1b[38;2;253;255;252m"),
                muted: S("\x1b[38;2;178;143;75m"),
                error: S("\x1b[38;2;239;45;86m"),
                facet_light: S("\x1b[38;2;164;182;143m"),
                facet_mid: S("\x1b[38;2;116;142;84m"),
                facet_dark: S("\x1b[38;2;93;110;72m"),
                mosaic_ring: [
                    S("\x1b[38;2;116;142;84m"),
                    S("\x1b[38;2;241;145;67m"),
                    S("\x1b[38;2;239;45;86m"),
                    S("\x1b[38;2;178;143;75m"),
                ],
                reset: RESET,
                bold: BOLD,
                is_light: false,
            },
            ThemeKind::Obsidian => Palette {
                accent: S("\x1b[38;2;56;189;248m"),
                secondary: S("\x1b[38;2;167;139;250m"),
                text: S("\x1b[38;2;248;250;252m"),
                muted: S("\x1b[38;2;148;163;184m"),
                error: S("\x1b[38;2;251;113;133m"),
                facet_light: S("\x1b[38;2;125;211;252m"),
                facet_mid: S("\x1b[38;2;56;189;248m"),
                facet_dark: S("\x1b[38;2;30;64;175m"),
                mosaic_ring: [
                    S("\x1b[38;2;56;189;248m"),
                    S("\x1b[38;2;167;139;250m"),
                    S("\x1b[38;2;251;113;133m"),
                    S("\x1b[38;2;148;163;184m"),
                ],
                reset: RESET,
                bold: BOLD,
                is_light: false,
            },
            ThemeKind::Amber => Palette {
                accent: S("\x1b[38;2;255;176;0m"),
                secondary: S("\x1b[38;2;255;209;102m"),
                text: S("\x1b[38;2;255;243;214m"),
                muted: S("\x1b[38;2;166;124;82m"),
                error: S("\x1b[38;2;239;71;111m"),
                facet_light: S("\x1b[38;2;255;224;138m"),
                facet_mid: S("\x1b[38;2;255;176;0m"),
                facet_dark: S("\x1b[38;2;153;92;0m"),
                mosaic_ring: [
                    S("\x1b[38;2;255;176;0m"),
                    S("\x1b[38;2;255;209;102m"),
                    S("\x1b[38;2;239;71;111m"),
                    S("\x1b[38;2;166;124;82m"),
                ],
                reset: RESET,
                bold: BOLD,
                is_light: false,
            },
            ThemeKind::Phosphor => Palette {
                accent: S("\x1b[38;2;16;185;129m"),
                secondary: S("\x1b[38;2;45;212;191m"),
                text: S("\x1b[38;2;236;253;245m"),
                muted: S("\x1b[38;2;110;231;183m"),
                error: S("\x1b[38;2;244;63;94m"),
                facet_light: S("\x1b[38;2;110;231;183m"),
                facet_mid: S("\x1b[38;2;16;185;129m"),
                facet_dark: S("\x1b[38;2;6;95;70m"),
                mosaic_ring: [
                    S("\x1b[38;2;16;185;129m"),
                    S("\x1b[38;2;45;212;191m"),
                    S("\x1b[38;2;244;63;94m"),
                    S("\x1b[38;2;110;231;183m"),
                ],
                reset: RESET,
                bold: BOLD,
                is_light: false,
            },
            // Cream-toned light mode aligned with the uncoalesced palette (high contrast on light terminals).
            ThemeKind::SandyShores => Palette {
                accent: S("\x1b[38;2;85;106;64m"),      // #556A40 deep moss
                secondary: S("\x1b[38;2;194;103;40m"),  // #C26728 warm terracotta
                text: S("\x1b[38;2;43;38;34m"),         // #2B2622 espresso ink
                muted: S("\x1b[38;2;124;106;88m"),      // #7C6A58 driftwood taupe
                error: S("\x1b[38;2;200;40;72m"),       // #C82848 deep watermelon
                facet_light: S("\x1b[38;2;140;162;108m"), // soft sage
                facet_mid: S("\x1b[38;2;85;106;64m"),   // deep moss
                facet_dark: S("\x1b[38;2;56;70;42m"),   // dark pine
                mosaic_ring: [
                    S("\x1b[38;2;85;106;64m"),
                    S("\x1b[38;2;194;103;40m"),
                    S("\x1b[38;2;200;40;72m"),
                    S("\x1b[38;2;168;139;104m"),
                ],
                reset: RESET,
                bold: BOLD,
                is_light: true,
            },
        }
    }

    pub fn active_palette(self) -> Palette {
        if color_disabled() {
            Palette::plain()
        } else {
            self.palette()
        }
    }

    pub fn swatch(self) -> String {
        let p = self.active_palette();
        let r = p.reset;
        format!(
            "{}■{r} {}●{r} {}■{r} {}●{r}",
            p.mosaic_ring[0], p.mosaic_ring[1], p.mosaic_ring[2], p.mosaic_ring[3]
        )
    }
}

/// The Peridot CLI mark (`assets/logos/Peridot_CLI_LogoX2.svg`) in 12 cols x 7 rows: the gem's
/// facets as a ring around a terminal screen holding a `>_` prompt. Half blocks give square
/// pixels, so only block elements and ASCII are used (no ambiguous-width glyphs).
/// Row 3 col 6 (`GEM_CORE_*_OFFSET`) is the blinking cursor (`_` <-> `█`).
pub fn peridot_gem_lines(cursor_block: bool, p: Palette) -> [String; 7] {
    let cursor = gem_cursor(cursor_block);
    let (l, m, d, a, r) = (p.facet_light, p.facet_mid, p.facet_dark, p.accent, p.reset);
    [
        format!("   {l}▄▄█{d}█▄▄{r}   "),
        format!("{l}▄▄██▀▀{d}▀▀██▄▄{r}"),
        format!("{m}██{r}        {m}██{r}"),
        format!("{m}██{r}   {a}>{cursor}{r}   {m}██{r}"),
        format!("{m}██{r}        {m}██{r}"),
        format!("{d}▀▀██▄▄{l}▄▄██▀▀{r}"),
        format!("   {d}▀▀█{l}█▀▀{r}   "),
    ]
}

pub fn gem_cursor(block: bool) -> char {
    if block {
        '█'
    } else {
        '_'
    }
}

/// 3x3 uncoalesced mosaic mark (centre cell always empty), used in setup header.
pub fn mosaic_lines(tick: usize, p: Palette) -> [String; 3] {
    let shapes = ["▪", "●", "▪", "▪", "▪", "●", "▪", "●"];
    let mut grid = [
        [String::new(), String::new(), String::new()],
        [String::new(), " ".to_string(), String::new()],
        [String::new(), String::new(), String::new()],
    ];
    let ring_coords = [
        (0, 0),
        (0, 1),
        (0, 2),
        (1, 2),
        (2, 2),
        (2, 1),
        (2, 0),
        (1, 0),
    ];
    let rst = p.reset;
    for (i, &(r, c)) in ring_coords.iter().enumerate() {
        let color = p.mosaic_ring[(i + tick) % p.mosaic_ring.len()];
        let glyph = shapes[(i + tick) % shapes.len()];
        grid[r][c] = format!("{color}{glyph}{rst}");
    }
    [
        format!("{} {} {}", grid[0][0], grid[0][1], grid[0][2]),
        format!("{}   {}", grid[1][0], grid[1][2]),
        format!("{} {} {}", grid[2][0], grid[2][1], grid[2][2]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for n in chars.by_ref() {
                    if n == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn six_themes_sandy_shores_and_custom_hex_roundtrip() {
        assert_eq!(ThemeKind::all().len(), 6);
        assert_eq!(ThemeKind::from_name("mosaic"), Some(ThemeKind::Uncoalesced));
        assert_eq!(ThemeKind::from_name("uncoalesced"), Some(ThemeKind::Uncoalesced));
        assert_eq!(ThemeKind::from_name("obsidian"), Some(ThemeKind::Obsidian));
        assert_eq!(ThemeKind::from_name("amber"), Some(ThemeKind::Amber));
        assert_eq!(ThemeKind::from_name("phosphor"), Some(ThemeKind::Phosphor));
        assert_eq!(ThemeKind::from_name("peridot"), Some(ThemeKind::Peridot));
        assert_eq!(ThemeKind::from_name("sandy-shores"), Some(ThemeKind::SandyShores));
        assert_eq!(ThemeKind::from_name("light"), Some(ThemeKind::SandyShores));
        assert!(ThemeKind::SandyShores.palette().is_light);
        assert_eq!(ThemeKind::from_name("bogus"), None);

        assert_eq!(parse_hex_rgb("#556A40").unwrap(), (0x55, 0x6A, 0x40));
        assert!(parse_hex_rgb("#12345").is_err());
        assert!(parse_hex_rgb("zzzzzz").is_err());

        let ct = CustomTheme {
            name: "sunset-test".into(),
            accent: "#FF7E5F".into(),
            secondary: "#FEB47B".into(),
            text: "#FFF8F0".into(),
            muted: "#B59A8B".into(),
            error: "#EF2D56".into(),
        };
        let parsed = CustomTheme::from_toml("sunset-test", &ct.to_toml()).unwrap();
        assert_eq!(parsed, ct);
        assert!(!parsed.to_palette().unwrap().is_light);
    }

    #[test]
    fn peridot_gem_is_12_cols_wide_symmetric_and_blinks_cursor() {
        let p = ThemeKind::Peridot.palette();
        let g0 = peridot_gem_lines(false, p);
        let g1 = peridot_gem_lines(true, p);
        for (i, row) in g0.iter().enumerate() {
            let plain = strip_ansi(row);
            assert_eq!(plain.chars().count(), 12, "row {i} width mismatch: {plain:?}");
            // East-Asian-ambiguous glyphs (●, ╱, │) are what broke the old gem's alignment.
            assert!(plain.chars().all(|c| " >_█▀▄".contains(c)), "row {i}: {plain:?}");
            if i as i16 != GEM_CORE_ROW_OFFSET {
                assert_eq!(plain, plain.chars().rev().collect::<String>(), "row {i} is lopsided");
            }
        }
        let r3_a = strip_ansi(&g0[GEM_CORE_ROW_OFFSET as usize]);
        let r3_b = strip_ansi(&g1[GEM_CORE_ROW_OFFSET as usize]);
        assert_eq!(r3_a.chars().nth(GEM_CORE_COL_OFFSET as usize), Some('_'));
        assert_eq!(r3_b.chars().nth(GEM_CORE_COL_OFFSET as usize), Some('█'));
    }

    #[test]
    fn mosaic_center_stays_empty() {
        let p = ThemeKind::Uncoalesced.palette();
        let f0 = mosaic_lines(0, p);
        assert!(f0[1].contains("   "), "centre cell must remain empty: {:?}", f0[1]);
    }

    #[test]
    fn plain_palette_emits_zero_ansi_escapes() {
        let p = Palette::plain();
        for row in peridot_gem_lines(false, p) {
            assert!(!row.contains('\x1b'), "unexpected escape in gem row: {row:?}");
        }
        for row in mosaic_lines(0, p) {
            assert!(!row.contains('\x1b'), "unexpected escape in mosaic row: {row:?}");
        }
    }

    #[test]
    fn color_disabled_and_reduced_motion_rules() {
        assert!(!color_disabled_from(None, None));
        assert!(!color_disabled_from(Some(""), Some("xterm-256color")));
        assert!(color_disabled_from(Some("1"), None));
        assert!(color_disabled_from(None, Some("dumb")));

        let mut cfg = std::collections::BTreeMap::new();
        assert!(!reduced_motion_from(None, None, &cfg));
        assert!(!reduced_motion_from(Some("0"), Some("false"), &cfg));
        assert!(reduced_motion_from(Some("1"), None, &cfg));
        assert!(reduced_motion_from(None, Some("true"), &cfg));
        cfg.insert("ui.reduced_motion".into(), "true".into());
        assert!(reduced_motion_from(None, None, &cfg));
        cfg.clear();
        cfg.insert("ui.blink".into(), "false".into());
        assert!(reduced_motion_from(None, None, &cfg));
    }
}
