// Engineered by uncoalesced
//! Live model discovery (`GET /v1/models` and Gemini `/v1beta/models`) plus curated offline fallbacks.

use crate::defaults::ANTHROPIC_VERSION;
use crate::{api_error, defaults, http, parse_body, resolve_api_key, LlmError, CLOUD_KINDS};
use pjson::Value;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub provider: String,
    pub supports_thinking: Option<bool>,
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
    items
        .iter()
        .map(|(id, thinking)| ModelInfo {
            id: (*id).to_string(),
            provider: kind.to_string(),
            supports_thinking: *thinking,
        })
        .collect()
}

fn parse_openai_models(provider: &str, v: &Value) -> Vec<ModelInfo> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let push_id = |id: &str, seen: &mut BTreeSet<String>, out: &mut Vec<ModelInfo>| {
        let clean = id.trim();
        if !clean.is_empty() && seen.insert(clean.to_string()) {
            out.push(ModelInfo {
                id: clean.to_string(),
                provider: provider.to_string(),
                supports_thinking: None,
            });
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
        out.push(ModelInfo {
            id: id.to_string(),
            provider: provider.to_string(),
            supports_thinking,
        });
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
            r#"{"models":[{"name":"models/gemini-4-hydrogen","thinking":true,"supportedGenerationMethods":["generateContent"]},{"name":"models/embedding-001","supportedGenerationMethods":["embedContent"]}]}"#,
        );
        let gem = list_models("gemini", Some(&gem_url), true, None).unwrap();
        let seen4 = h4.join().unwrap();
        assert_eq!(seen4.header("x-goog-api-key").as_deref(), Some("AIza-models-test"));
        assert_eq!(gem.len(), 1);
        assert_eq!(gem[0].id, "gemini-4-hydrogen");
        assert_eq!(gem[0].supports_thinking, Some(true));
        match prev_gem {
            Some(v) => std::env::set_var("GEMINI_API_KEY", v),
            None => std::env::remove_var("GEMINI_API_KEY"),
        }
    }
}
