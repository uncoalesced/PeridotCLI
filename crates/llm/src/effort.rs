// Engineered by uncoalesced
//! Hybrid model effort & thinking resolver.
//! Combines live `/models` thinking capability, model-family capability tables, and `[effort]` config overrides.

use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffortProfile {
    pub levels: Vec<String>,
    pub default_level: String,
    pub supports_thinking: bool,
}

fn svec(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_string()).collect()
}

/// Resolve valid effort levels for `(kind, model)`.
/// Thinking is enabled by default (`default_level != "fast"`) unless the model does not support thinking.
pub fn resolve_effort_profile(
    kind: &str,
    model: &str,
    live_thinking: Option<bool>,
    overrides: &BTreeMap<String, Vec<String>>,
) -> EffortProfile {
    let model_l = model.trim().to_ascii_lowercase();
    let kind_l = kind.trim().to_ascii_lowercase();

    if let Some(custom) = match_override(&model_l, overrides) {
        if !custom.is_empty() {
            let can_think = live_thinking != Some(false) && custom.iter().any(|l| !l.eq_ignore_ascii_case("fast"));
            let default_level = pick_default(&custom, can_think);
            return EffortProfile {
                levels: custom,
                default_level,
                supports_thinking: can_think,
            };
        }
    }

    if live_thinking == Some(false) {
        return EffortProfile {
            levels: svec(&["fast"]),
            default_level: "fast".into(),
            supports_thinking: false,
        };
    }

    if model_l.contains("gemini") || kind_l == "gemini" {
        if model_l.contains("hydrogen") {
            return EffortProfile {
                levels: svec(&["fast", "low", "medium", "high"]),
                default_level: "medium".into(),
                supports_thinking: true,
            };
        }
        if model_l.contains("neon") || model_l.contains("carbon") {
            return EffortProfile {
                levels: svec(&["fast", "medium", "high"]),
                default_level: "medium".into(),
                supports_thinking: true,
            };
        }
        return EffortProfile {
            levels: svec(&["fast", "low", "medium", "high"]),
            default_level: "medium".into(),
            supports_thinking: true,
        };
    }

    if model_l.contains("claude") || kind_l == "anthropic" {
        return EffortProfile {
            levels: svec(&["fast", "low", "medium", "high", "max"]),
            default_level: "medium".into(),
            supports_thinking: true,
        };
    }

    if kind_l == "openai"
        || model_l.starts_with("o1")
        || model_l.starts_with("o3")
        || model_l.starts_with("o4")
        || model_l.starts_with("gpt-5")
        || model_l.starts_with("gpt-6")
    {
        return EffortProfile {
            levels: svec(&["fast", "low", "medium", "high", "xhigh"]),
            default_level: "medium".into(),
            supports_thinking: true,
        };
    }

    EffortProfile {
        levels: svec(&["fast", "low", "medium", "high"]),
        default_level: "medium".into(),
        supports_thinking: true,
    }
}

fn match_override(model_l: &str, overrides: &BTreeMap<String, Vec<String>>) -> Option<Vec<String>> {
    if let Some(v) = overrides.get(model_l) {
        return Some(v.clone());
    }
    let mut best: Option<(usize, &Vec<String>)> = None;
    for (pat, levels) in overrides {
        let p = pat.trim().to_ascii_lowercase();
        if !p.is_empty() && model_l.contains(&p) && best.map_or(true, |(blen, _)| p.len() > blen) {
            best = Some((p.len(), levels));
        }
    }
    best.map(|(_, v)| v.clone())
}

fn pick_default(levels: &[String], supports_thinking: bool) -> String {
    if !supports_thinking {
        return levels.first().cloned().unwrap_or_else(|| "fast".into());
    }
    if let Some(m) = levels.iter().find(|l| l.eq_ignore_ascii_case("medium")) {
        return m.clone();
    }
    levels
        .iter()
        .find(|l| !l.eq_ignore_ascii_case("fast"))
        .or_else(|| levels.first())
        .cloned()
        .unwrap_or_else(|| "medium".into())
}

/// Parse `[effort]` entries from flat config map (`effort.<pattern> = "fast,medium,high"`).
pub fn overrides_from_config(cfg: &BTreeMap<String, String>) -> BTreeMap<String, Vec<String>> {
    let mut out = BTreeMap::new();
    for (k, v) in cfg {
        if let Some(pat) = k.strip_prefix("effort.") {
            let levels: Vec<String> = v
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty())
                .collect();
            if !levels.is_empty() {
                out.insert(pat.trim().to_ascii_lowercase(), levels);
            }
        }
    }
    out
}

/// Thinking is ON by default whenever supported unless explicitly set to `"fast"`.
pub fn thinking_enabled(effort: &str, supports_thinking: bool) -> bool {
    supports_thinking && !effort.trim().eq_ignore_ascii_case("fast")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_dynamic_family_counts_and_thinking_default() {
        let empty = BTreeMap::new();

        let hydro = resolve_effort_profile("gemini", "gemini-4-hydrogen", Some(true), &empty);
        assert_eq!(hydro.levels, svec(&["fast", "low", "medium", "high"]));
        assert_eq!(hydro.default_level, "medium");
        assert!(thinking_enabled(&hydro.default_level, hydro.supports_thinking));
        assert!(!thinking_enabled("fast", hydro.supports_thinking));

        let neon = resolve_effort_profile("gemini", "gemini-4-neon", Some(true), &empty);
        assert_eq!(neon.levels, svec(&["fast", "medium", "high"]));
        assert_eq!(neon.default_level, "medium");

        let carbon = resolve_effort_profile("gemini", "gemini-4-carbon", None, &empty);
        assert_eq!(carbon.levels, svec(&["fast", "medium", "high"]));

        let claude = resolve_effort_profile("anthropic", "claude-opus-5-5", None, &empty);
        assert_eq!(claude.levels, svec(&["fast", "low", "medium", "high", "max"]));

        let no_think = resolve_effort_profile("gemini", "gemini-plain", Some(false), &empty);
        assert_eq!(no_think.levels, svec(&["fast"]));
        assert!(!no_think.supports_thinking);
        assert!(!thinking_enabled(&no_think.default_level, no_think.supports_thinking));
    }

    #[test]
    fn config_overrides_take_precedence() {
        let mut cfg = BTreeMap::new();
        cfg.insert("effort.custom-moe".into(), "fast, medium, ultra".into());
        let ov = overrides_from_config(&cfg);
        let p = resolve_effort_profile("llama-server", "my-custom-moe-7b", None, &ov);
        assert_eq!(p.levels, svec(&["fast", "medium", "ultra"]));
        assert_eq!(p.default_level, "medium");
        assert!(p.supports_thinking);
    }
}
