// Engineered by uncoalesced
//! Default-ON contextual tips engine (`/tips` / `/tip on|off|enable|disable`).
//! Guides first-time keyboard-only users without spoon-feeding. Zero telemetry.

use std::collections::{BTreeMap, BTreeSet};

pub const OPT_OUT_FOOTER: &str = "To turn off tips, enter /tip off or /tip disable.";

pub struct Tip {
    pub id: &'static str,
    pub trigger: &'static str,
    pub body: &'static str,
}

pub const TIP_CATALOG: &[Tip] = &[
    Tip {
        id: "welcome-onboarding",
        trigger: "startup",
        body: "First time here? Run `/onboarding` to set your role, keys, Agent Wire, theme, and per-repo skills using only your keyboard.",
    },
    Tip {
        id: "mode-cycle",
        trigger: "turn",
        body: "Press `Shift+Tab` anytime to cycle permissions (`plan` -> `manual` -> `accept-edits` -> `auto`).",
    },
    Tip {
        id: "paste-chips",
        trigger: "turn",
        body: "Long pastes collapse into `[Pasted text #1]`. Press `Up` to inspect/edit the text inline, or `Alt+V` (`Option+V` on macOS) to paste an image.",
    },
    Tip {
        id: "wire-internet",
        trigger: "web",
        body: "Need live web, Reddit, HN, GitHub releases, or arXiv? Toggle `/wire on` (always off automatically when `[cloud] enabled = false`).",
    },
    Tip {
        id: "undo-changes",
        trigger: "edit",
        body: "Every file edit records a SHA-256 checkpoint. Use `/diff` to review or `/undo --changes` to roll back safely.",
    },
    Tip {
        id: "context-debug",
        trigger: "compact",
        body: "Run `/context` to inspect system prompt sections, pruning stats, and token budgets before running `/compact`.",
    },
    Tip {
        id: "custom-theme",
        trigger: "theme",
        body: "Try `/theme sandy-shores` for our cream light mode or `/theme custom` to build a 5-hex theme saved to `~/.prdt/themes/`.",
    },
    Tip {
        id: "models-hub",
        trigger: "model",
        body: "Use `peridot models recommend` or `peridot models search --uncensored <q>` to match Hugging Face / Hugging Bay models to your VRAM.",
    },
    Tip {
        id: "media-suite",
        trigger: "media",
        body: "Local diffusion (`sd-server`) is ON by default. Run `peridot media doctor` to inspect backends, or opt out anytime via `peridot setup`.",
    },
    Tip {
        id: "ponytail-levels",
        trigger: "code",
        body: "Switch coding discipline with `/ponytail [off|lite|full|ultra|review|audit]` (defaults to `ultra`).",
    },
];

pub fn tips_enabled(cfg: &BTreeMap<String, String>) -> bool {
    cfg.get("ui.tips")
        .map(|v| {
            let t = v.trim();
            !t.eq_ignore_ascii_case("false") && !t.eq_ignore_ascii_case("off") && t != "0"
        })
        .unwrap_or(true)
}

pub fn set_tips_enabled(cfg: &mut BTreeMap<String, String>, on: bool) {
    cfg.insert("ui.tips".into(), if on { "true" } else { "false" }.into());
}

pub struct TipEngine {
    shown: BTreeSet<&'static str>,
    events_since_tip: usize,
    cooldown: usize,
}

impl Default for TipEngine {
    fn default() -> Self {
        Self::new(2)
    }
}

impl TipEngine {
    pub fn new(cooldown: usize) -> Self {
        Self {
            shown: BTreeSet::new(),
            events_since_tip: cooldown,
            cooldown,
        }
    }

    /// Return at most one unseen tip matching `trigger`, respecting cooldown and `[ui] tips`.
    pub fn maybe_tip(&mut self, cfg: &BTreeMap<String, String>, trigger: &str) -> Option<String> {
        if !tips_enabled(cfg) {
            return None;
        }
        self.events_since_tip += 1;
        if trigger != "startup" && self.events_since_tip <= self.cooldown {
            return None;
        }
        let tip = TIP_CATALOG
            .iter()
            .find(|t| t.trigger == trigger && !self.shown.contains(t.id))
            .or_else(|| {
                if trigger == "turn" {
                    TIP_CATALOG.iter().find(|t| !self.shown.contains(t.id))
                } else {
                    None
                }
            })?;
        self.shown.insert(tip.id);
        self.events_since_tip = 0;
        Some(format!("Tip: {} {OPT_OUT_FOOTER}", tip.body))
    }

    pub fn format_all() -> String {
        let mut out = String::from("Peridot Contextual Tips:\n");
        for (i, t) in TIP_CATALOG.iter().enumerate() {
            out.push_str(&format!("  {}. [{}] {}\n", i + 1, t.trigger, t.body));
        }
        out.push_str(&format!("\n{OPT_OUT_FOOTER}"));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tips_default_on_dedup_cooldown_and_exact_footer() {
        let mut cfg = BTreeMap::new();
        assert!(tips_enabled(&cfg));
        let mut eng = TipEngine::new(1);
        let t1 = eng.maybe_tip(&cfg, "startup").expect("startup tip");
        assert!(t1.ends_with(OPT_OUT_FOOTER));
        assert!(eng.maybe_tip(&cfg, "turn").is_none(), "cooldown blocks immediate second tip");
        let t2 = eng.maybe_tip(&cfg, "turn").expect("tip after cooldown");
        assert!(t2.ends_with(OPT_OUT_FOOTER));
        assert_ne!(t1, t2);

        set_tips_enabled(&mut cfg, false);
        assert!(!tips_enabled(&cfg));
        assert!(eng.maybe_tip(&cfg, "startup").is_none());
    }
}
