//! Provider layer. One trait, three wire formats:
//! - `openai`: OpenAI Chat Completions (local llama-server / strata-poly over loopback, OpenAI cloud)
//! - `anthropic`: Anthropic Messages API
//! - `gemini`: Gemini generateContent
//! Cloud calls go through `curl.exe` with headers fed on stdin (see `http`), so keys never
//! touch a command line, a URL, a log or the disk.

pub mod anthropic;
pub mod effort;
pub mod gemini;
pub mod http;
pub mod models;
pub mod openai;
pub mod router;

use pjson::Value;
use std::fmt;

/// Model ids and API versions drift: keep them here only.
pub mod defaults {
    pub const ANTHROPIC_MODEL: &str = "claude-opus-5-5";
    pub const ANTHROPIC_VERSION: &str = "2026-10-21";
    pub const ANTHROPIC_URL: &str = "https://api.anthropic.com";
    pub const OPENAI_MODEL: &str = "gpt-6.2-astra";
    pub const OPENAI_URL: &str = "https://api.openai.com";
    pub const GEMINI_MODEL: &str = "gemini-4-hydrogen";
    pub const GEMINI_URL: &str = "https://generativelanguage.googleapis.com";
    pub const NIM_MODEL: &str = "nvidia/nemotron-3.5-lightning-30b-a3b";
    pub const NIM_URL: &str = "https://integrate.api.nvidia.com";
    pub const LOCAL_URL: &str = "http://127.0.0.1:8080";
    pub const MAX_TOKENS: i64 = 16000;
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    /// JSON Schema object.
    pub parameters: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// Parsed arguments; `Value::Str(raw)` when the model sent invalid JSON.
    pub args: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ToolResult {
    pub id: String,
    pub name: String,
    pub content: String,
    pub is_error: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImagePart {
    pub mime: String,
    pub data_b64: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    User(String),
    UserMultimodal { text: String, images: Vec<ImagePart> },
    /// `raw`: the provider's own assistant content, replayed verbatim on the next request
    /// (Anthropic thinking blocks and Gemini thought signatures must come back unchanged).
    Assistant { text: String, tool_calls: Vec<ToolCall>, raw: Option<Value> },
    ToolResults(Vec<ToolResult>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Stop {
    End,
    ToolUse,
    MaxTokens,
    Other(String),
}

#[derive(Debug, Clone)]
pub struct ChatRequest {
    pub system: String,
    pub messages: Vec<Message>,
    pub tools: Vec<ToolSpec>,
    pub max_tokens: i64,
    pub effort: Option<String>,
    pub thinking: bool,
    /// Ask the provider to cache the prompt. Only Anthropic needs asking.
    pub cache: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Usage {
    /// Every prompt token, cached or not, on every provider.
    pub input: u64,
    pub output: u64,
    /// The part of `input` read from the prompt cache.
    pub cached_input: Option<u64>,
    /// The part of `input` written to the prompt cache.
    pub cache_write: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatResponse {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    pub stop: Stop,
    pub raw: Option<Value>,
    pub usage: Option<Usage>,
}

pub(crate) fn opt_u64(v: Option<&Value>) -> Option<u64> {
    v.and_then(|x| x.as_int()).and_then(|n| u64::try_from(n).ok())
}

pub(crate) fn build_usage(
    input: Option<u64>,
    output: Option<u64>,
    cached_input: Option<u64>,
) -> Option<Usage> {
    if input.is_none() && output.is_none() {
        return None;
    }
    Some(Usage {
        input: input.unwrap_or(0),
        output: output.unwrap_or(0),
        cached_input,
        cache_write: None,
    })
}

impl ChatResponse {
    pub fn into_message(self) -> Message {
        Message::Assistant { text: self.text, tool_calls: self.tool_calls, raw: self.raw }
    }
}

impl Message {
    /// JSON form used by session files: `{"type":"user"|"assistant"|"tool_results", ...}`.
    pub fn to_json(&self) -> Value {
        use pjson::obj;
        match self {
            Message::User(t) => obj([("type", "user".into()), ("text", t.as_str().into())]),
            Message::UserMultimodal { text, images } => obj([
                ("type", "user_multimodal".into()),
                ("text", text.as_str().into()),
                (
                    "images",
                    Value::Arr(
                        images
                            .iter()
                            .map(|img| {
                                obj([
                                    ("mime", img.mime.as_str().into()),
                                    ("data_b64", img.data_b64.as_str().into()),
                                    ("label", img.label.as_str().into()),
                                ])
                            })
                            .collect(),
                    ),
                ),
            ]),
            Message::Assistant { text, tool_calls, raw } => obj([
                ("type", "assistant".into()),
                ("text", text.as_str().into()),
                ("tool_calls", Value::Arr(tool_calls.iter().map(|c| obj([("id", c.id.as_str().into()), ("name", c.name.as_str().into()), ("args", c.args.clone())])).collect())),
                ("raw", raw.clone().unwrap_or(Value::Null)),
            ]),
            Message::ToolResults(rs) => obj([
                ("type", "tool_results".into()),
                ("results", Value::Arr(rs.iter().map(|r| obj([
                    ("id", r.id.as_str().into()),
                    ("name", r.name.as_str().into()),
                    ("content", r.content.as_str().into()),
                    ("is_error", r.is_error.into()),
                ])).collect())),
            ]),
        }
    }

    pub fn from_json(v: &Value) -> Result<Message, String> {
        let s = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string).ok_or(format!("missing '{k}'"));
        let arr = |k: &str| v.get(k).and_then(|x| x.as_arr()).cloned().unwrap_or_default();
        match v.get("type").and_then(|t| t.as_str()) {
            Some("user") => Ok(Message::User(s(v, "text")?)),
            Some("user_multimodal") => {
                let text = s(v, "text")?;
                let images = arr("images")
                    .iter()
                    .map(|img| {
                        Ok(ImagePart {
                            mime: s(img, "mime")?,
                            data_b64: s(img, "data_b64")?,
                            label: img.get("label").and_then(|x| x.as_str()).unwrap_or("[Image]").to_string(),
                        })
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(Message::UserMultimodal { text, images })
            }
            Some("assistant") => Ok(Message::Assistant {
                text: s(v, "text")?,
                tool_calls: arr("tool_calls")
                    .iter()
                    .map(|c| Ok(ToolCall { id: s(c, "id")?, name: s(c, "name")?, args: c.get("args").cloned().unwrap_or(Value::Null) }))
                    .collect::<Result<_, String>>()?,
                raw: v.get("raw").filter(|r| **r != Value::Null).cloned(),
            }),
            Some("tool_results") => Ok(Message::ToolResults(
                arr("results")
                    .iter()
                    .map(|r| Ok(ToolResult { id: s(r, "id")?, name: s(r, "name")?, content: s(r, "content")?, is_error: r.get("is_error").map(|b| b.truthy()).unwrap_or(false) }))
                    .collect::<Result<_, String>>()?,
            )),
            other => Err(format!("unknown message type {other:?}")),
        }
    }
}

/// Clear provider-specific raw blocks when switching between providers so Anthropic/Gemini never collide.
pub fn sanitize_history_on_provider_switch(history: &mut [Message], old_kind: &str, new_kind: &str) {
    if old_kind == new_kind {
        return;
    }
    for m in history.iter_mut() {
        if let Message::Assistant { raw, .. } = m {
            *raw = None;
        }
    }
}

/// Error text is redacted when built; Display and Debug never show a key.
#[derive(Debug, Clone)]
pub struct LlmError(String);

impl LlmError {
    pub fn new(msg: impl Into<String>, secret: Option<&str>) -> Self {
        LlmError(redact(&msg.into(), secret))
    }
}

impl fmt::Display for LlmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LlmError {}

pub fn redact(text: &str, secret: Option<&str>) -> String {
    match secret {
        Some(s) if s.len() >= 4 => text.replace(s, "***"),
        _ => text.to_string(),
    }
}

pub trait Provider {
    fn name(&self) -> &str;
    fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, LlmError>;
}

pub const LOCAL_KINDS: [&str; 2] = ["llama-server", "strata-poly"];
pub const CLOUD_KINDS: [&str; 4] = ["anthropic", "openai", "gemini", "nim"];

/// Env var names a config may name as `env_key`.
pub fn valid_env_key(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_uppercase())
        && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

pub(crate) fn resolve_api_key(kind: &str, env_key: Option<&str>) -> Result<String, LlmError> {
    if let Some(k) = env_key {
        if !valid_env_key(k) {
            return Err(LlmError::new(format!("invalid env_key '{k}': use A-Z, 0-9 and _, starting with a letter"), None));
        }
    }
    let key_from = |default_var: &str| -> Result<String, LlmError> {
        let var = env_key.unwrap_or(default_var);
        match std::env::var(var) {
            Ok(k) if !k.trim().is_empty() => Ok(k.trim().to_string()),
            _ => Err(LlmError::new(format!("{kind}: set the {var} environment variable"), None)),
        }
    };
    match kind {
        "openai" => key_from("OPENAI_API_KEY"),
        "anthropic" => key_from("ANTHROPIC_API_KEY"),
        "gemini" => key_from("GEMINI_API_KEY"),
        "nim" => match env_key {
            Some(_) => key_from("NVIDIA_API_KEY"),
            None => match std::env::var("NVIDIA_API_KEY").ok().filter(|k| !k.trim().is_empty()) {
                Some(k) => Ok(k.trim().to_string()),
                None => match std::env::var("NIM_API_KEY").ok().filter(|k| !k.trim().is_empty()) {
                    Some(k) => Ok(k.trim().to_string()),
                    None => Err(LlmError::new("nim: set the NVIDIA_API_KEY (or NIM_API_KEY) environment variable", None)),
                },
            },
        },
        other => Err(LlmError::new(format!("provider '{other}' has no cloud key"), None)),
    }
}

/// Build a provider. Cloud keys are read from the env var the user set: the kind's default
/// (e.g. ANTHROPIC_API_KEY) or `env_key` from a `[providers.<name>]` config entry.
pub fn provider(
    kind: &str,
    model: Option<&str>,
    base_url: Option<&str>,
    cloud_enabled: bool,
    env_key: Option<&str>,
) -> Result<Box<dyn Provider>, LlmError> {
    if let Some(k) = env_key {
        if !valid_env_key(k) {
            return Err(LlmError::new(format!("invalid env_key '{k}': use A-Z, 0-9 and _, starting with a letter"), None));
        }
    }
    if CLOUD_KINDS.contains(&kind) && !cloud_enabled {
        return Err(LlmError::new("cloud providers are off: set [cloud] enabled = true in config", None));
    }
    match kind {
        "llama-server" | "strata-poly" => {
            let url = base_url.unwrap_or(defaults::LOCAL_URL);
            http::check_local_url(url)?;
            Ok(Box::new(openai::OpenAi::local(kind, url, model.unwrap_or("local"))))
        }
        "openai" => {
            let url = base_url.unwrap_or(defaults::OPENAI_URL);
            http::check_cloud_url(url)?;
            Ok(Box::new(openai::OpenAi::cloud(url, model.unwrap_or(defaults::OPENAI_MODEL), resolve_api_key("openai", env_key)?)?))
        }
        "anthropic" => {
            let url = base_url.unwrap_or(defaults::ANTHROPIC_URL);
            http::check_cloud_url(url)?;
            Ok(Box::new(anthropic::Anthropic::new(url, model.unwrap_or(defaults::ANTHROPIC_MODEL), resolve_api_key("anthropic", env_key)?)?))
        }
        "gemini" => {
            let url = base_url.unwrap_or(defaults::GEMINI_URL);
            http::check_cloud_url(url)?;
            Ok(Box::new(gemini::Gemini::new(url, model.unwrap_or(defaults::GEMINI_MODEL), resolve_api_key("gemini", env_key)?)?))
        }
        "nim" => {
            let url = base_url.unwrap_or(defaults::NIM_URL);
            http::check_cloud_url(url)?;
            Ok(Box::new(openai::OpenAi::nim(url, model.unwrap_or(defaults::NIM_MODEL), resolve_api_key("nim", env_key)?)?))
        }
        other => Err(LlmError::new(
            format!("unknown provider '{other}' (use one of: llama-server, strata-poly, anthropic, openai, gemini, nim)"),
            None,
        )),
    }
}

/// Error message from a non-2xx JSON body (`{"error":{"message":..}}` on all three APIs),
/// else the raw body cut to 500 chars. Always redacted.
pub(crate) fn api_error(provider: &str, status: u16, body: &str, secret: Option<&str>) -> LlmError {
    let msg = pjson::parse(body)
        .ok()
        .and_then(|v| v.get("error").and_then(|e| e.get("message")).and_then(|m| m.as_str()).map(str::to_string))
        .unwrap_or_else(|| body.chars().take(500).collect());
    LlmError::new(format!("{provider}: HTTP {status}: {msg}"), secret)
}

pub(crate) fn parse_body(provider: &str, body: &str, secret: Option<&str>) -> Result<Value, LlmError> {
    pjson::parse(body).map_err(|e| {
        let head: String = body.chars().take(300).collect();
        LlmError::new(format!("{provider}: bad JSON reply ({e}): {head}"), secret)
    })
}

/// Model ids are put in URLs (Gemini) and request bodies: keep them to a safe alphabet.
/// Permits Hugging Face / Hugging Bay / abliterated / quantized tags including `@`.
pub(crate) fn check_model(model: &str) -> Result<(), LlmError> {
    if !model.is_empty() && model.chars().all(|c| c.is_ascii_alphanumeric() || "._-:/@".contains(c)) && !model.contains("..") {
        Ok(())
    } else {
        Err(LlmError::new(format!("invalid model id '{model}'"), None))
    }
}

#[cfg(test)]
pub(crate) mod mock;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redaction_hides_key_in_display_and_debug() {
        let key = "sk-test-SECRET-1234";
        let e = api_error("anthropic", 401, r#"{"error":{"message":"invalid x-api-key sk-test-SECRET-1234"}}"#, Some(key));
        assert!(!e.to_string().contains(key));
        assert!(!format!("{e:?}").contains(key));
        assert!(e.to_string().contains("***"));
    }

    #[test]
    fn cloud_off_flag_blocks_cloud_providers() {
        let err = provider("anthropic", None, None, false, None).err().unwrap();
        assert!(err.to_string().contains("cloud providers are off"));
        assert!(provider("llama-server", None, None, false, None).is_ok());
    }

    #[test]
    fn message_json_round_trip() {
        let msgs = vec![
            Message::User("hi".into()),
            Message::Assistant {
                text: "ok".into(),
                tool_calls: vec![ToolCall { id: "c1".into(), name: "read".into(), args: pjson::parse(r#"{"path":"a"}"#).unwrap() }],
                raw: Some(pjson::parse(r#"[{"type":"thinking","signature":"s"}]"#).unwrap()),
            },
            Message::Assistant { text: "".into(), tool_calls: vec![], raw: None },
            Message::ToolResults(vec![ToolResult { id: "c1".into(), name: "read".into(), content: "x".into(), is_error: true }]),
        ];
        for m in msgs {
            let back = Message::from_json(&pjson::parse(&pjson::dumps(&m.to_json())).unwrap()).unwrap();
            assert_eq!(back, m);
        }
        let mm = Message::UserMultimodal {
            text: "describe".into(),
            images: vec![ImagePart {
                mime: "image/png".into(),
                data_b64: "AQID".into(),
                label: "[Image #1]".into(),
            }],
        };
        let mm_back = Message::from_json(&pjson::parse(&pjson::dumps(&mm.to_json())).unwrap()).unwrap();
        assert_eq!(mm_back, mm);

        let req = ChatRequest {
            system: String::new(),
            messages: vec![mm],
            tools: vec![],
            max_tokens: 128,
            effort: None,
            thinking: false,
            cache: false,
        };
        let oai = pjson::dumps(&openai::build_body(&req, "gpt-6.2-astra", true));
        assert!(oai.contains("data:image/png;base64,AQID"));
        let ant = pjson::dumps(&anthropic::build_body(&req, "claude-opus-5-5"));
        assert!(ant.contains("\"type\":\"image\"") && ant.contains("\"data\":\"AQID\""));
        let gem = pjson::dumps(&gemini::build_body("gemini-4-hydrogen", &req));
        assert!(gem.contains("\"inlineData\"") && gem.contains("\"data\":\"AQID\""));
    }

    #[test]
    fn env_key_names_are_checked() {
        assert!(provider("openai", None, None, true, Some("bad-name")).err().unwrap().to_string().contains("invalid env_key"));
        assert!(provider("openai", None, None, true, Some("")).is_err());
        std::env::set_var("PCLI_TEST_KEY_42", "sk-test-custom");
        assert!(provider("openai", None, None, true, Some("PCLI_TEST_KEY_42")).is_ok());
        std::env::remove_var("PCLI_TEST_KEY_42");
        assert!(provider("openai", None, None, true, Some("PCLI_TEST_KEY_42")).err().unwrap().to_string().contains("PCLI_TEST_KEY_42"));
    }

    #[test]
    fn model_ids_are_checked() {
        assert!(check_model("claude-opus-5-5").is_ok());
        assert!(check_model("models/x").is_ok());
        assert!(check_model("x?key=1").is_err());
        assert!(check_model("../x").is_err());
    }

    #[test]
    fn nim_provider_uses_nvidia_or_nim_api_key() {
        let prev_nv = std::env::var("NVIDIA_API_KEY").ok();
        let prev_nim = std::env::var("NIM_API_KEY").ok();
        std::env::remove_var("NVIDIA_API_KEY");
        std::env::remove_var("NIM_API_KEY");
        assert!(provider("nim", None, None, true, None).is_err());

        std::env::set_var("NIM_API_KEY", "nvapi-fallback-test");
        assert!(provider("nim", None, None, true, None).is_ok());
        std::env::remove_var("NIM_API_KEY");

        std::env::set_var("NVIDIA_API_KEY", "nvapi-primary-test");
        assert!(provider("nim", None, None, true, None).is_ok());

        if let Some(v) = prev_nv { std::env::set_var("NVIDIA_API_KEY", v); } else { std::env::remove_var("NVIDIA_API_KEY"); }
        if let Some(v) = prev_nim { std::env::set_var("NIM_API_KEY", v); } else { std::env::remove_var("NIM_API_KEY"); }
    }
}
