// Engineered by uncoalesced
//! Themes (5 built-ins), 7x15 faceted hexagonal Peridot ASCII gem, and uncoalesced mosaic mark.

pub const RESET: &str = "\x1b[0m";
pub const BOLD: &str = "\x1b[1m";

pub const GEM_CORE_COL_OFFSET: i16 = 7;
pub const GEM_CORE_ROW_OFFSET: i16 = 3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ThemeKind {
    Peridot,
    Uncoalesced,
    Obsidian,
    Amber,
    Phosphor,
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub accent: &'static str,
    pub secondary: &'static str,
    pub text: &'static str,
    pub muted: &'static str,
    pub error: &'static str,
    pub facet_light: &'static str,
    pub facet_mid: &'static str,
    pub facet_dark: &'static str,
    pub gem_core: &'static str,
    pub mosaic_ring: [&'static str; 4],
    pub reset: &'static str,
    pub bold: &'static str,
}

impl Palette {
    pub const fn plain() -> Self {
        Self {
            accent: "",
            secondary: "",
            text: "",
            muted: "",
            error: "",
            facet_light: "",
            facet_mid: "",
            facet_dark: "",
            gem_core: "",
            mosaic_ring: ["", "", "", ""],
            reset: "",
            bold: "",
        }
    }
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
        ]
    }

    pub fn from_name(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "peridot" => Some(ThemeKind::Peridot),
            "uncoalesced" | "mosaic" => Some(ThemeKind::Uncoalesced),
            "obsidian" => Some(ThemeKind::Obsidian),
            "amber" => Some(ThemeKind::Amber),
            "phosphor" => Some(ThemeKind::Phosphor),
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
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            ThemeKind::Peridot => "v1.3.1 Lime + Dusty Grape + Mint Cream",
            ThemeKind::Uncoalesced => "Full Mosaic palette: Palm Leaf + Sandy Brown + Watermelon + Moss",
            ThemeKind::Obsidian => "Ice Cyan + Violet + Cool Slate",
            ThemeKind::Amber => "Classic CRT Amber + Warm Gold + Copper",
            ThemeKind::Phosphor => "Emerald + Teal + Soft Mint",
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            ThemeKind::Peridot => Palette {
                accent: "\x1b[38;2;0;255;25m",
                secondary: "\x1b[38;2;140;135;201m",
                text: "\x1b[38;2;239;249;240m",
                muted: "\x1b[38;2;161;130;118m",
                error: "\x1b[38;2;239;45;86m",
                facet_light: "\x1b[38;2;159;180;136m", // #9FB488 sage highlight
                facet_mid: "\x1b[38;2;116;142;84m",    // #748E54 olive mid
                facet_dark: "\x1b[38;2;85;106;64m",    // #556A40 deep moss
                gem_core: "\x1b[38;2;255;209;102m",    // #FFD166 yellow core
                mosaic_ring: [
                    "\x1b[38;2;0;255;25m",
                    "\x1b[38;2;140;135;201m",
                    "\x1b[38;2;161;130;118m",
                    "\x1b[38;2;239;249;240m",
                ],
                reset: RESET,
                bold: BOLD,
            },
            ThemeKind::Uncoalesced => Palette {
                accent: "\x1b[38;2;241;145;67m",
                secondary: "\x1b[38;2;116;142;84m",
                text: "\x1b[38;2;253;255;252m",
                muted: "\x1b[38;2;178;143;75m",
                error: "\x1b[38;2;239;45;86m",
                facet_light: "\x1b[38;2;159;180;136m",
                facet_mid: "\x1b[38;2;116;142;84m",
                facet_dark: "\x1b[38;2;85;106;64m",
                gem_core: "\x1b[38;2;255;209;102m",
                mosaic_ring: [
                    "\x1b[38;2;116;142;84m",
                    "\x1b[38;2;241;145;67m",
                    "\x1b[38;2;239;45;86m",
                    "\x1b[38;2;178;143;75m",
                ],
                reset: RESET,
                bold: BOLD,
            },
            ThemeKind::Obsidian => Palette {
                accent: "\x1b[38;2;56;189;248m",
                secondary: "\x1b[38;2;167;139;250m",
                text: "\x1b[38;2;248;250;252m",
                muted: "\x1b[38;2;148;163;184m",
                error: "\x1b[38;2;251;113;133m",
                facet_light: "\x1b[38;2;125;211;252m",
                facet_mid: "\x1b[38;2;56;189;248m",
                facet_dark: "\x1b[38;2;30;64;175m",
                gem_core: "\x1b[38;2;255;209;102m",
                mosaic_ring: [
                    "\x1b[38;2;56;189;248m",
                    "\x1b[38;2;167;139;250m",
                    "\x1b[38;2;251;113;133m",
                    "\x1b[38;2;148;163;184m",
                ],
                reset: RESET,
                bold: BOLD,
            },
            ThemeKind::Amber => Palette {
                accent: "\x1b[38;2;255;176;0m",
                secondary: "\x1b[38;2;255;209;102m",
                text: "\x1b[38;2;255;243;214m",
                muted: "\x1b[38;2;166;124;82m",
                error: "\x1b[38;2;239;71;111m",
                facet_light: "\x1b[38;2;255;224;138m",
                facet_mid: "\x1b[38;2;255;176;0m",
                facet_dark: "\x1b[38;2;153;92;0m",
                gem_core: "\x1b[38;2;255;209;102m",
                mosaic_ring: [
                    "\x1b[38;2;255;176;0m",
                    "\x1b[38;2;255;209;102m",
                    "\x1b[38;2;239;71;111m",
                    "\x1b[38;2;166;124;82m",
                ],
                reset: RESET,
                bold: BOLD,
            },
            ThemeKind::Phosphor => Palette {
                accent: "\x1b[38;2;16;185;129m",
                secondary: "\x1b[38;2;45;212;191m",
                text: "\x1b[38;2;236;253;245m",
                muted: "\x1b[38;2;110;231;183m",
                error: "\x1b[38;2;244;63;94m",
                facet_light: "\x1b[38;2;110;231;183m",
                facet_mid: "\x1b[38;2;16;185;129m",
                facet_dark: "\x1b[38;2;6;95;70m",
                gem_core: "\x1b[38;2;255;209;102m",
                mosaic_ring: [
                    "\x1b[38;2;16;185;129m",
                    "\x1b[38;2;45;212;191m",
                    "\x1b[38;2;244;63;94m",
                    "\x1b[38;2;110;231;183m",
                ],
                reset: RESET,
                bold: BOLD,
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

/// Wide, balanced 15-col x 7-row faceted hexagonal Peridot crystal matching the brand PNG.
/// Row 3 col 7 (`GEM_CORE_COL_OFFSET`) holds the blinking yellow core (`●` <-> `*`).
pub fn peridot_gem_lines(blink_star: bool, p: Palette) -> [String; 7] {
    let core = if blink_star { '*' } else { '●' };
    let fl = p.facet_light;
    let fm = p.facet_mid;
    let fd = p.facet_dark;
    let gc = p.gem_core;
    let rst = p.reset;
    [
        format!("     {fl}╱█{fd}│█╲{rst}     "),
        format!("   {fl}╱███{fd}│███╲{rst}   "),
        format!(" {fl}╱█████{fd}│█████╲{rst} "),
        format!(" {fm}│████ {gc}{core}{fm} ████│{rst} "),
        format!(" {fd}╲█████{fl}│█████╱{rst} "),
        format!("   {fd}╲███{fl}│███╱{rst}   "),
        format!("     {fd}╲█{fl}│█╱{rst}     "),
    ]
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
    fn five_themes_and_mosaic_alias_work() {
        assert_eq!(ThemeKind::all().len(), 5);
        assert_eq!(ThemeKind::from_name("mosaic"), Some(ThemeKind::Uncoalesced));
        assert_eq!(ThemeKind::from_name("uncoalesced"), Some(ThemeKind::Uncoalesced));
        assert_eq!(ThemeKind::from_name("obsidian"), Some(ThemeKind::Obsidian));
        assert_eq!(ThemeKind::from_name("amber"), Some(ThemeKind::Amber));
        assert_eq!(ThemeKind::from_name("phosphor"), Some(ThemeKind::Phosphor));
        assert_eq!(ThemeKind::from_name("peridot"), Some(ThemeKind::Peridot));
        assert_eq!(ThemeKind::from_name("bogus"), None);
    }

    #[test]
    fn peridot_gem_is_15_cols_wide_and_blinks_center() {
        let p = ThemeKind::Peridot.palette();
        let g0 = peridot_gem_lines(false, p);
        let g1 = peridot_gem_lines(true, p);
        for (i, row) in g0.iter().enumerate() {
            let plain = strip_ansi(row);
            assert_eq!(plain.chars().count(), 15, "row {i} width mismatch: {:?}", plain);
        }
        let r3_a = strip_ansi(&g0[GEM_CORE_ROW_OFFSET as usize]);
        let r3_b = strip_ansi(&g1[GEM_CORE_ROW_OFFSET as usize]);
        assert_eq!(r3_a.chars().nth(GEM_CORE_COL_OFFSET as usize), Some('●'));
        assert_eq!(r3_b.chars().nth(GEM_CORE_COL_OFFSET as usize), Some('*'));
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
