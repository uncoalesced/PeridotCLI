// Engineered by uncoalesced
//! Live model discovery (`GET /v1/models` and Gemini `/v1beta/models`) plus curated offline fallbacks.

use crate::defaults::ANTHROPIC_VERSION;
use crate::{api_error, defaults, http, parse_body, resolve_api_key, LlmError, CLOUD_KINDS};
use pjson::Value;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    Local,
    Fast,
    Standard,
    Frontier,
}

impl Tier {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "local" => Some(Self::Local),
            "fast" => Some(Self::Fast),
            "standard" => Some(Self::Standard),
            "frontier" => Some(Self::Frontier),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Fast => "fast",
            Self::Standard => "standard",
            Self::Frontier => "frontier",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub provider: String,
    pub supports_thinking: Option<bool>,
    pub context_window: Option<u32>,
    pub supports_tools: Option<bool>,
    pub supports_structured: Option<bool>,
    pub supports_vision: Option<bool>,
    pub latency_tier: Option<Tier>,
    pub cost_tier: Option<Tier>,
}

impl ModelInfo {
    pub fn new(id: impl Into<String>, provider: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            provider: provider.into(),
            supports_thinking: None,
            context_window: None,
            supports_tools: None,
            supports_structured: None,
            supports_vision: None,
            latency_tier: None,
            cost_tier: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CapabilityOverride {
    pub supports_thinking: Option<bool>,
    pub context_window: Option<u32>,
    pub supports_tools: Option<bool>,
    pub supports_structured: Option<bool>,
    pub supports_vision: Option<bool>,
    pub latency_tier: Option<Tier>,
    pub cost_tier: Option<Tier>,
}

impl CapabilityOverride {
    fn merge_over(&mut self, base: &CapabilityOverride) {
        if self.supports_thinking.is_none() {
            self.supports_thinking = base.supports_thinking;
        }
        if self.context_window.is_none() {
            self.context_window = base.context_window;
        }
        if self.supports_tools.is_none() {
            self.supports_tools = base.supports_tools;
        }
        if self.supports_structured.is_none() {
            self.supports_structured = base.supports_structured;
        }
        if self.supports_vision.is_none() {
            self.supports_vision = base.supports_vision;
        }
        if self.latency_tier.is_none() {
            self.latency_tier = base.latency_tier;
        }
        if self.cost_tier.is_none() {
            self.cost_tier = base.cost_tier;
        }
    }

    fn apply_field(&mut self, field: &str, val: &str) -> bool {
        let parse_bool = |s: &str| match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" | "yes" | "on" => Some(true),
            "false" | "0" | "no" | "off" => Some(false),
            _ => None,
        };
        match field.trim().to_ascii_lowercase().as_str() {
            "supports_thinking" | "thinking" => {
                if let Some(b) = parse_bool(val) {
                    self.supports_thinking = Some(b);
                }
                true
            }
            "context_window" | "context" | "ctx" => {
                if let Ok(n) = val.trim().parse::<u32>() {
                    self.context_window = Some(n);
                }
                true
            }
            "supports_tools" | "tools" => {
                if let Some(b) = parse_bool(val) {
                    self.supports_tools = Some(b);
                }
                true
            }
            "supports_structured" | "structured" => {
                if let Some(b) = parse_bool(val) {
                    self.supports_structured = Some(b);
                }
                true
            }
            "supports_vision" | "vision" => {
                if let Some(b) = parse_bool(val) {
                    self.supports_vision = Some(b);
                }
                true
            }
            "latency_tier" | "latency" => {
                if let Some(t) = Tier::parse(val) {
                    self.latency_tier = Some(t);
                }
                true
            }
            "cost_tier" | "cost" => {
                if let Some(t) = Tier::parse(val) {
                    self.cost_tier = Some(t);
                }
                true
            }
            _ => false,
        }
    }
}

fn is_capability_field(field: &str) -> bool {
    matches!(
        field.trim().to_ascii_lowercase().as_str(),
        "supports_thinking"
            | "thinking"
            | "context_window"
            | "context"
            | "ctx"
            | "supports_tools"
            | "tools"
            | "supports_structured"
            | "structured"
            | "supports_vision"
            | "vision"
            | "latency_tier"
            | "latency"
            | "cost_tier"
            | "cost"
    )
}

/// Parse `[capabilities.<pattern>]` entries from flat config map.
/// Supports both `capabilities.<pattern>.<field> = <val>` and shorthand
/// `capabilities.<pattern> = "context_window=128000,supports_tools=true"`.
pub fn capability_overrides_from_config(cfg: &BTreeMap<String, String>) -> BTreeMap<String, CapabilityOverride> {
    let mut out: BTreeMap<String, CapabilityOverride> = BTreeMap::new();
    for (k, v) in cfg {
        let Some(rest) = k.strip_prefix("capabilities.") else {
            continue;
        };
        if let Some((pat, field)) = rest.rsplit_once('.') {
            if is_capability_field(field) {
                let pat_l = pat.trim().to_ascii_lowercase();
                if !pat_l.is_empty() {
                    out.entry(pat_l).or_default().apply_field(field, v);
                }
                continue;
            }
        }
        let pat_l = rest.trim().to_ascii_lowercase();
        if pat_l.is_empty() {
            continue;
        }
        let entry = out.entry(pat_l).or_default();
        for part in v.split([',', ';']) {
            if let Some((fk, fv)) = part.split_once('=') {
                entry.apply_field(fk, fv);
            }
        }
    }
    out
}

fn builtin_capabilities(kind: &str, model: &str) -> CapabilityOverride {
    let model_l = model.trim().to_ascii_lowercase();
    let kind_l = kind.trim().to_ascii_lowercase();

    if matches!(kind_l.as_str(), "llama-server" | "strata-poly") {
        let thinking = if model_l == "local" { Some(true) } else { None };
        return CapabilityOverride {
            supports_thinking: thinking,
            context_window: None,
            supports_tools: Some(true),
            supports_structured: None,
            supports_vision: None,
            latency_tier: Some(Tier::Local),
            cost_tier: Some(Tier::Local),
        };
    }

    // Curated entries seeded from `fallback_models` using longest-substring family matching.
    let table: &[(&str, CapabilityOverride)] = &[
        (
            defaults::NIM_MODEL,
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                latency_tier: Some(Tier::Fast),
                cost_tier: Some(Tier::Fast),
                ..Default::default()
            },
        ),
        (
            "nvidia/llama-3.3-nemotron-super-49b-v1.5",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Standard),
                ..Default::default()
            },
        ),
        (
            "qwen2.5-coder",
            CapabilityOverride {
                supports_thinking: Some(false),
                supports_tools: Some(true),
                latency_tier: Some(Tier::Fast),
                cost_tier: Some(Tier::Fast),
                ..Default::default()
            },
        ),
        (
            "deepseek-r1",
            CapabilityOverride {
                supports_thinking: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Standard),
                ..Default::default()
            },
        ),
        (
            "claude-opus",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Frontier),
                ..Default::default()
            },
        ),
        (
            "claude-fable",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Frontier),
                ..Default::default()
            },
        ),
        (
            "claude-sonnet",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Standard),
                ..Default::default()
            },
        ),
        (
            "claude-haiku",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Fast),
                cost_tier: Some(Tier::Fast),
                ..Default::default()
            },
        ),
        (
            "gpt-6.2-astra",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Frontier),
                ..Default::default()
            },
        ),
        (
            "gpt-5",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Frontier),
                ..Default::default()
            },
        ),
        (
            "o3",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Frontier),
                ..Default::default()
            },
        ),
        (
            "o4-mini",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Fast),
                cost_tier: Some(Tier::Fast),
                ..Default::default()
            },
        ),
        (
            "gemini-4-hydrogen",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Frontier),
                ..Default::default()
            },
        ),
        (
            "gemini-2.5-pro",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Standard),
                cost_tier: Some(Tier::Frontier),
                ..Default::default()
            },
        ),
        (
            "gemini-4-neon",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Fast),
                cost_tier: Some(Tier::Fast),
                ..Default::default()
            },
        ),
        (
            "gemini-4-carbon",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Fast),
                cost_tier: Some(Tier::Fast),
                ..Default::default()
            },
        ),
        (
            "gemini-2.5-flash",
            CapabilityOverride {
                supports_thinking: Some(true),
                supports_tools: Some(true),
                supports_structured: Some(true),
                supports_vision: Some(true),
                latency_tier: Some(Tier::Fast),
                cost_tier: Some(Tier::Fast),
                ..Default::default()
            },
        ),
    ];

    let mut best: Option<(usize, &CapabilityOverride)> = None;
    for (pat, cap) in table {
        let p = pat.to_ascii_lowercase();
        if model_l.contains(&p) && best.map_or(true, |(blen, _)| p.len() > blen) {
            best = Some((p.len(), cap));
        }
    }
    best.map(|(_, c)| c.clone()).unwrap_or_default()
}

/// Resolve model capabilities with precedence:
/// 1. `[capabilities.<pattern>]` config overrides (longest-substring match)
/// 2. Live metadata (`ModelInfo` from discovery, if supplied)
/// 3. Built-in family table seeded from `fallback_models`
pub fn resolve_capabilities(
    kind: &str,
    model: &str,
    live: Option<&ModelInfo>,
    overrides: &BTreeMap<String, CapabilityOverride>,
) -> ModelInfo {
    let model_l = model.trim().to_ascii_lowercase();

    // Collect matching config override patterns ordered shortest-to-longest so longest wins per field.
    let mut matched: Vec<(usize, &CapabilityOverride)> = overrides
        .iter()
        .filter_map(|(pat, ov)| {
            let p = pat.trim().to_ascii_lowercase();
            (!p.is_empty() && model_l.contains(&p)).then_some((p.len(), ov))
        })
        .collect();
    matched.sort_by_key(|(len, _)| *len);

    let mut resolved = CapabilityOverride::default();
    for (_, ov) in matched.into_iter().rev() {
        resolved.merge_over(ov);
    }

    if let Some(l) = live {
        resolved.merge_over(&CapabilityOverride {
            supports_thinking: l.supports_thinking,
            context_window: l.context_window,
            supports_tools: l.supports_tools,
            supports_structured: l.supports_structured,
            supports_vision: l.supports_vision,
            latency_tier: l.latency_tier,
            cost_tier: l.cost_tier,
        });
    }

    let builtin = builtin_capabilities(kind, model);
    resolved.merge_over(&builtin);

    ModelInfo {
        id: model.to_string(),
        provider: kind.to_string(),
        supports_thinking: resolved.supports_thinking,
        context_window: resolved.context_window,
        supports_tools: resolved.supports_tools,
        supports_structured: resolved.supports_structured,
        supports_vision: resolved.supports_vision,
        latency_tier: resolved.latency_tier,
        cost_tier: resolved.cost_tier,
    }
}

/// Curated offline fallback models for a provider kind when offline or unreachable.
pub fn fallback_models(kind: &str) -> Vec<ModelInfo> {
    let items: &[(&str, Option<bool>)] = match kind {
        "llama-server" | "strata-poly" => &[("local", Some(true))],
        "nim" => &[
            (defaults::NIM_MODEL, Some(true)),
            ("nvidia/llama-3.3-nemotron-super-49b-v1.5", Some(true)),
            ("qwen/qwen2.5-coder-32b-instruct", Some(false)),
            ("deepseek-ai/deepseek-r1", Some(true)),
        ],
        "anthropic" => &[
            (defaults::ANTHROPIC_MODEL, Some(true)),
            ("claude-sonnet-5-5", Some(true)),
            ("claude-haiku-5-5", Some(true)),
            ("claude-fable-5-2", Some(true)),
        ],
        "openai" => &[
            (defaults::OPENAI_MODEL, Some(true)),
            ("gpt-5", Some(true)),
            ("o3", Some(true)),
            ("o4-mini", Some(true)),
        ],
        "gemini" => &[
            (defaults::GEMINI_MODEL, Some(true)),
            ("gemini-4-neon", Some(true)),
            ("gemini-4-carbon", Some(true)),
            ("gemini-2.5-pro", Some(true)),
            ("gemini-2.5-flash", Some(true)),
        ],
        _ => &[],
    };
    let empty = BTreeMap::new();
    items
        .iter()
        .map(|(id, thinking)| {
            let mut info = resolve_capabilities(kind, id, None, &empty);
            if info.supports_thinking.is_none() {
                info.supports_thinking = *thinking;
            }
            info
        })
        .collect()
}

fn parse_openai_models(provider: &str, v: &Value) -> Vec<ModelInfo> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let push_id = |id: &str, seen: &mut BTreeSet<String>, out: &mut Vec<ModelInfo>| {
        let clean = id.trim();
        if !clean.is_empty() && seen.insert(clean.to_string()) {
            out.push(ModelInfo::new(clean, provider));
        }
    };
    if let Some(arr) = v.get("data").and_then(|d| d.as_arr()) {
        for item in arr {
            if let Some(id) = item.get("id").and_then(|x| x.as_str()) {
                push_id(id, &mut seen, &mut out);
            }
        }
    }
    if out.is_empty() {
        if let Some(arr) = v.get("models").and_then(|d| d.as_arr()) {
            for item in arr {
                if let Some(id) = item.get("id").or_else(|| item.get("name")).and_then(|x| x.as_str()) {
                    push_id(id, &mut seen, &mut out);
                }
            }
        }
    }
    out
}

fn parse_gemini_models(provider: &str, v: &Value) -> Vec<ModelInfo> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let Some(arr) = v.get("models").and_then(|m| m.as_arr()) else {
        return out;
    };
    for item in arr {
        if let Some(methods) = item.get("supportedGenerationMethods").and_then(|m| m.as_arr()) {
            let can_generate = methods
                .iter()
                .filter_map(|x| x.as_str())
                .any(|m| m == "generateContent");
            if !can_generate {
                continue;
            }
        }
        let Some(raw_name) = item.get("name").and_then(|x| x.as_str()) else {
            continue;
        };
        let id = raw_name.strip_prefix("models/").unwrap_or(raw_name).trim();
        if id.is_empty() || !seen.insert(id.to_string()) {
            continue;
        }
        let supports_thinking = item.get("thinking").map(|t| t.truthy());
        let context_window = item
            .get("inputTokenLimit")
            .and_then(|x| x.as_int())
            .and_then(|n| u32::try_from(n).ok());
        let mut info = ModelInfo::new(id, provider);
        info.supports_thinking = supports_thinking;
        info.context_window = context_window;
        out.push(info);
    }
    out
}

/// Fetch live models from a local engine (loopback) or an authenticated cloud provider.
/// Never contacts cloud endpoints if `cloud_enabled` is false.
pub fn list_models(
    kind: &str,
    base_url: Option<&str>,
    cloud_enabled: bool,
    env_key: Option<&str>,
) -> Result<Vec<ModelInfo>, LlmError> {
    if CLOUD_KINDS.contains(&kind) && !cloud_enabled {
        return Err(LlmError::new(
            "cloud providers are off: set [cloud] enabled = true in config",
            None,
        ));
    }
    match kind {
        "llama-server" | "strata-poly" => {
            let url = format!("{}/v1/models", base_url.unwrap_or(defaults::LOCAL_URL).trim_end_matches('/'));
            let (status, text) = http::get_loopback(&url, &[], 5)?;
            if !(200..300).contains(&status) {
                return Err(api_error(kind, status, &text, None));
            }
            let v = parse_body(kind, &text, None)?;
            Ok(parse_openai_models(kind, &v))
        }
        "openai" | "nim" => {
            let default_url = if kind == "nim" { defaults::NIM_URL } else { defaults::OPENAI_URL };
            let url = format!("{}/v1/models", base_url.unwrap_or(default_url).trim_end_matches('/'));
            let key = resolve_api_key(kind, env_key)?;
            let auth = format!("Bearer {key}");
            let (status, text) = http::get_curl(&url, &[("Authorization", &auth)], Some(&key), 8)?;
            if !(200..300).contains(&status) {
                return Err(api_error(kind, status, &text, Some(&key)));
            }
            let v = parse_body(kind, &text, Some(&key))?;
            Ok(parse_openai_models(kind, &v))
        }
        "anthropic" => {
            let url = format!("{}/v1/models", base_url.unwrap_or(defaults::ANTHROPIC_URL).trim_end_matches('/'));
            let key = resolve_api_key(kind, env_key)?;
            let (status, text) = http::get_curl(
                &url,
                &[("x-api-key", &key), ("anthropic-version", ANTHROPIC_VERSION)],
                Some(&key),
                8,
            )?;
            if !(200..300).contains(&status) {
                return Err(api_error(kind, status, &text, Some(&key)));
            }
            let v = parse_body(kind, &text, Some(&key))?;
            Ok(parse_openai_models(kind, &v))
        }
        "gemini" => {
            let url = format!("{}/v1beta/models", base_url.unwrap_or(defaults::GEMINI_URL).trim_end_matches('/'));
            let key = resolve_api_key(kind, env_key)?;
            let (status, text) = http::get_curl(&url, &[("x-goog-api-key", &key)], Some(&key), 8)?;
            if !(200..300).contains(&status) {
                return Err(api_error(kind, status, &text, Some(&key)));
            }
            let v = parse_body(kind, &text, Some(&key))?;
            Ok(parse_gemini_models(kind, &v))
        }
        other => Err(LlmError::new(format!("unknown provider '{other}'"), None)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock;

    #[test]
    fn list_models_blocks_cloud_when_disabled() {
        let err = list_models("gemini", None, false, None).unwrap_err();
        assert!(err.to_string().contains("cloud providers are off"));
    }

    #[test]
    fn list_models_fetches_local_openai_anthropic_and_gemini() {
        let (local_url, h1) = mock::serve_once(200, r#"{"data":[{"id":"qwen3-coder.gguf"}]}"#);
        let local = list_models("llama-server", Some(&local_url), false, None).unwrap();
        let _ = h1.join().unwrap();
        assert_eq!(local[0].id, "qwen3-coder.gguf");

        let prev_oai = std::env::var("OPENAI_API_KEY").ok();
        std::env::set_var("OPENAI_API_KEY", "sk-test-models-oai");
        let (oai_url, h2) = mock::serve_once(200, r#"{"data":[{"id":"gpt-6.2-astra"},{"id":"o4-mini"}]}"#);
        let oai = list_models("openai", Some(&oai_url), true, None).unwrap();
        let seen2 = h2.join().unwrap();
        assert_eq!(seen2.header("authorization").as_deref(), Some("Bearer sk-test-models-oai"));
        assert_eq!(oai.len(), 2);
        match prev_oai {
            Some(v) => std::env::set_var("OPENAI_API_KEY", v),
            None => std::env::remove_var("OPENAI_API_KEY"),
        }

        let prev_ant = std::env::var("ANTHROPIC_API_KEY").ok();
        std::env::set_var("ANTHROPIC_API_KEY", "sk-ant-models-test");
        let (ant_url, h3) = mock::serve_once(200, r#"{"data":[{"id":"claude-opus-5-5"}]}"#);
        let ant = list_models("anthropic", Some(&ant_url), true, None).unwrap();
        let seen3 = h3.join().unwrap();
        assert_eq!(seen3.header("x-api-key").as_deref(), Some("sk-ant-models-test"));
        assert_eq!(ant[0].id, "claude-opus-5-5");
        match prev_ant {
            Some(v) => std::env::set_var("ANTHROPIC_API_KEY", v),
            None => std::env::remove_var("ANTHROPIC_API_KEY"),
        }

        let prev_gem = std::env::var("GEMINI_API_KEY").ok();
        std::env::set_var("GEMINI_API_KEY", "AIza-models-test");
        let (gem_url, h4) = mock::serve_once(
            200,
            r#"{"models":[{"name":"models/gemini-4-hydrogen","thinking":true,"inputTokenLimit":1048576,"supportedGenerationMethods":["generateContent"]},{"name":"models/embedding-001","supportedGenerationMethods":["embedContent"]}]}"#,
        );
        let gem = list_models("gemini", Some(&gem_url), true, None).unwrap();
        let seen4 = h4.join().unwrap();
        assert_eq!(seen4.header("x-goog-api-key").as_deref(), Some("AIza-models-test"));
        assert_eq!(gem.len(), 1);
        assert_eq!(gem[0].id, "gemini-4-hydrogen");
        assert_eq!(gem[0].supports_thinking, Some(true));
        assert_eq!(gem[0].context_window, Some(1_048_576));
        match prev_gem {
            Some(v) => std::env::set_var("GEMINI_API_KEY", v),
            None => std::env::remove_var("GEMINI_API_KEY"),
        }
    }

    #[test]
    fn capability_resolution_precedence_override_live_builtin() {
        let mut cfg = BTreeMap::new();
        // Shorter general pattern vs longer specific pattern (longest-substring wins)
        cfg.insert("capabilities.gemini.context_window".into(), "32768".into());
        cfg.insert("capabilities.gemini.supports_vision".into(), "false".into());
        cfg.insert("capabilities.gemini-4-hydrogen.context_window".into(), "262144".into());
        cfg.insert("capabilities.gemini-4-hydrogen.cost_tier".into(), "standard".into());

        let overrides = capability_overrides_from_config(&cfg);

        // Live metadata from Gemini discovery (inputTokenLimit + thinking=false)
        let mut live = ModelInfo::new("gemini-4-hydrogen", "gemini");
        live.context_window = Some(1_048_576);
        live.supports_thinking = Some(false);

        let resolved = resolve_capabilities("gemini", "gemini-4-hydrogen", Some(&live), &overrides);
        // Config override (longest pattern) beats live inputTokenLimit and shorter pattern
        assert_eq!(resolved.context_window, Some(262_144));
        // Shorter config pattern beats built-in supports_vision=Some(true)
        assert_eq!(resolved.supports_vision, Some(false));
        // Config override beats built-in cost_tier=Frontier
        assert_eq!(resolved.cost_tier, Some(Tier::Standard));
        // Live metadata beats built-in supports_thinking=Some(true)
        assert_eq!(resolved.supports_thinking, Some(false));
        // Built-in family table fills remaining known fields
        assert_eq!(resolved.supports_tools, Some(true));
        assert_eq!(resolved.supports_structured, Some(true));
        assert_eq!(resolved.latency_tier, Some(Tier::Standard));

        // Without config override, live metadata beats built-in family table
        let empty = BTreeMap::new();
        let live_wins = resolve_capabilities("gemini", "gemini-4-hydrogen", Some(&live), &empty);
        assert_eq!(live_wins.context_window, Some(1_048_576));
        assert_eq!(live_wins.supports_thinking, Some(false));
        assert_eq!(live_wins.cost_tier, Some(Tier::Frontier));

        // Without override or live, built-in family table is used; unknown models stay None
        let unknown = resolve_capabilities("custom", "mystery-model", None, &empty);
        assert_eq!(unknown.context_window, None);
        assert_eq!(unknown.supports_thinking, None);
        assert_eq!(unknown.supports_tools, None);
        assert_eq!(unknown.latency_tier, None);
        assert_eq!(unknown.cost_tier, None);
    }
}
