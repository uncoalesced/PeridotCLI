// Engineered by uncoalesced
//! Provider-specific prompt deduplication profiles derived from the 17-provider corpus.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderFamily {
    Anthropic,
    OpenAi,
    Gemini,
    DeepSeek,
    Qwen,
    Kimi,
    Mistral,
    XAi,
    Local,
    Other,
}

impl ProviderFamily {
    pub fn as_str(self) -> &'static str {
        match self {
            ProviderFamily::Anthropic => "anthropic",
            ProviderFamily::OpenAi => "openai",
            ProviderFamily::Gemini => "gemini",
            ProviderFamily::DeepSeek => "deepseek",
            ProviderFamily::Qwen => "qwen",
            ProviderFamily::Kimi => "kimi",
            ProviderFamily::Mistral => "mistral",
            ProviderFamily::XAi => "xai",
            ProviderFamily::Local => "local",
            ProviderFamily::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderPromptProfile {
    pub family: ProviderFamily,
    pub inject_safety_boundary: bool,
    pub inject_concise_override: bool,
    pub inject_verify_nudge: bool,
    pub xml_sections_preferred: bool,
}

impl ProviderPromptProfile {
    pub fn from_provider(kind: &str, model: Option<&str>, is_local: bool) -> Self {
        if is_local {
            return Self {
                family: ProviderFamily::Local,
                inject_safety_boundary: true,
                inject_concise_override: false,
                inject_verify_nudge: true,
                xml_sections_preferred: false,
            };
        }
        let k = kind.to_ascii_lowercase();
        let m = model.unwrap_or("").to_ascii_lowercase();

        if k.contains("anthropic") || k.contains("claude") || m.contains("claude") {
            return Self {
                family: ProviderFamily::Anthropic,
                inject_safety_boundary: false,
                inject_concise_override: true,
                inject_verify_nudge: false,
                xml_sections_preferred: true,
            };
        }
        if k.contains("gemini") || k.contains("google") || m.contains("gemini") {
            return Self {
                family: ProviderFamily::Gemini,
                inject_safety_boundary: false,
                inject_concise_override: true,
                inject_verify_nudge: true,
                xml_sections_preferred: false,
            };
        }
        if k.contains("deepseek") || m.contains("deepseek") {
            // deepseek-chat default system prompt is barebones (~0.4 KB); keep full invariants.
            return Self {
                family: ProviderFamily::DeepSeek,
                inject_safety_boundary: true,
                inject_concise_override: false,
                inject_verify_nudge: true,
                xml_sections_preferred: false,
            };
        }
        if k.contains("qwen") || m.contains("qwen") {
            return Self {
                family: ProviderFamily::Qwen,
                inject_safety_boundary: true,
                inject_concise_override: false,
                inject_verify_nudge: true,
                xml_sections_preferred: false,
            };
        }
        if k.contains("kimi") || k.contains("moonshot") || m.contains("kimi") {
            return Self {
                family: ProviderFamily::Kimi,
                inject_safety_boundary: true,
                inject_concise_override: false,
                inject_verify_nudge: true,
                xml_sections_preferred: false,
            };
        }
        if k.contains("mistral") || m.contains("mistral") {
            return Self {
                family: ProviderFamily::Mistral,
                inject_safety_boundary: false,
                inject_concise_override: false,
                inject_verify_nudge: true,
                xml_sections_preferred: false,
            };
        }
        if k.contains("xai") || k.contains("grok") || m.contains("grok") {
            return Self {
                family: ProviderFamily::XAi,
                inject_safety_boundary: true,
                inject_concise_override: false,
                inject_verify_nudge: true,
                xml_sections_preferred: false,
            };
        }
        if k.contains("openai") || m.starts_with("gpt-") || m.starts_with("o1") || m.starts_with("o3") || m.starts_with("o4") || m.contains("codex") {
            return Self {
                family: ProviderFamily::OpenAi,
                inject_safety_boundary: false,
                inject_concise_override: false,
                inject_verify_nudge: false,
                xml_sections_preferred: false,
            };
        }
        Self {
            family: ProviderFamily::Other,
            inject_safety_boundary: true,
            inject_concise_override: false,
            inject_verify_nudge: true,
            xml_sections_preferred: false,
        }
    }
}
