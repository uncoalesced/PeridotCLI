// Engineered by uncoalesced
//! Multi-candidate model role router with transient-only fallback and cross-provider history sanitization.

use crate::{ChatRequest, ChatResponse, LlmError, Provider};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelTarget {
    pub provider: String,
    pub model: Option<String>,
}

impl ModelTarget {
    /// Parse `"provider:model"` using `split_once(':')`, or bare `"provider"`.
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        if s.is_empty() {
            return None;
        }
        if let Some((p, m)) = s.split_once(':') {
            let provider = p.trim();
            if provider.is_empty() {
                return None;
            }
            let model_trimmed = m.trim();
            let model = (!model_trimmed.is_empty()).then(|| model_trimmed.to_string());
            Some(Self {
                provider: provider.to_string(),
                model,
            })
        } else {
            Some(Self {
                provider: s.to_string(),
                model: None,
            })
        }
    }

    pub fn label(&self) -> String {
        match &self.model {
            Some(m) => format!("{}:{m}", self.provider),
            None => self.provider.clone(),
        }
    }
}

impl fmt::Display for ModelTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RouterConfig {
    pub roles: BTreeMap<String, ModelTarget>,
    pub fallbacks: BTreeMap<String, Vec<ModelTarget>>,
}

impl RouterConfig {
    /// Parse `[models.roles]` (`models.roles.<role>`) and `[models.fallback]` (`models.fallback.<role>`).
    pub fn from_config(cfg: &BTreeMap<String, String>) -> Self {
        let mut out = Self::default();
        for (k, v) in cfg {
            if let Some(role) = k.strip_prefix("models.roles.") {
                let role_l = role.trim().to_ascii_lowercase();
                if !role_l.is_empty() {
                    if let Some(target) = ModelTarget::parse(v) {
                        out.roles.insert(role_l, target);
                    }
                }
            } else if let Some(role) = k.strip_prefix("models.fallback.") {
                let role_l = role.trim().to_ascii_lowercase();
                if !role_l.is_empty() {
                    let list: Vec<ModelTarget> = v
                        .split(';')
                        .filter_map(ModelTarget::parse)
                        .collect();
                    if !list.is_empty() {
                        out.fallbacks.insert(role_l, list);
                    }
                }
            }
        }
        out
    }

    /// Ordered deduplicated candidate list (`primary` followed by `fallback.<role>`).
    pub fn candidates_for(&self, role: &str) -> Vec<ModelTarget> {
        let role_l = role.trim().to_ascii_lowercase();
        let mut out = Vec::new();
        if let Some(primary) = self.roles.get(&role_l) {
            out.push(primary.clone());
        }
        if let Some(chain) = self.fallbacks.get(&role_l) {
            for c in chain {
                if !out.contains(c) {
                    out.push(c.clone());
                }
            }
        }
        out
    }

    pub fn has_role(&self, role: &str) -> bool {
        let role_l = role.trim().to_ascii_lowercase();
        self.roles.contains_key(&role_l)
    }

    pub fn chat_role<F>(
        &self,
        role: &str,
        req: &ChatRequest,
        build_provider: F,
        on_fallback: &mut dyn FnMut(&str, &str, &str),
    ) -> Result<(ChatResponse, ModelTarget), LlmError>
    where
        F: FnMut(&ModelTarget) -> Result<Box<dyn Provider>, LlmError>,
    {
        let candidates = self.candidates_for(role);
        if candidates.is_empty() {
            return Err(LlmError::new(
                format!("unknown or unconfigured model role '{}'", role.trim()),
                None,
            ));
        }
        route_chat_with(&candidates, req, build_provider, on_fallback)
    }
}

fn extract_http_status(lower: &str) -> Option<u16> {
    let bytes = lower.as_bytes();
    let mut i = 0;
    while let Some(pos) = lower[i..].find("http ") {
        let start = i + pos + 5;
        if start + 3 <= bytes.len() {
            let code_bytes = &bytes[start..start + 3];
            let next_ok = bytes
                .get(start + 3)
                .map_or(true, |b| !b.is_ascii_alphanumeric());
            if next_ok && code_bytes.iter().all(|b| b.is_ascii_digit()) {
                if let Ok(code) = std::str::from_utf8(code_bytes).ok().and_then(|s| s.parse::<u16>().ok()).ok_or(()) {
                    return Some(code);
                }
            }
        }
        i += pos + 5;
    }
    None
}

/// True ONLY for transient/upstream transport failures (HTTP 429, 5xx, curl timeouts, loopback/connect failures).
/// False for config/policy/client errors (cloud-off, missing keys, invalid env_key/model, unknown provider, HTTP 400/401/403/404).
pub fn is_transient_error(err: &LlmError) -> bool {
    let lower = err.to_string().to_ascii_lowercase();

    if lower.contains("cloud providers are off")
        || lower.contains("invalid env_key")
        || (lower.contains("set the ") && lower.contains("environment variable"))
        || lower.contains("unknown provider")
        || lower.contains("invalid model id")
    {
        return false;
    }

    if let Some(status) = extract_http_status(&lower) {
        return status == 429 || (500..=599).contains(&status);
    }

    lower.contains("timed out")
        || lower.contains("exit 28")
        || lower.contains("exit code: 28")
        || lower.contains("exit status: 28")
        || lower.contains("connection refused")
        || lower.contains("actively refused")
        || lower.contains("failed to connect")
        || lower.contains("could not resolve")
        || lower.contains("empty reply")
        || lower.contains("curl exited")
        || lower.contains("connection reset")
}

/// Route a chat request through `candidates`, falling back ONLY on transient errors.
/// Sanitizes `messages` when switching across provider kinds (`prev_kind != next_kind`).
pub fn route_chat_with<F>(
    candidates: &[ModelTarget],
    req: &ChatRequest,
    mut build_provider: F,
    on_fallback: &mut dyn FnMut(&str, &str, &str),
) -> Result<(ChatResponse, ModelTarget), LlmError>
where
    F: FnMut(&ModelTarget) -> Result<Box<dyn Provider>, LlmError>,
{
    if candidates.is_empty() {
        return Err(LlmError::new("router: no model candidates configured", None));
    }

    let mut active_req = req.clone();
    let mut prev_kind: Option<String> = None;

    for (idx, target) in candidates.iter().enumerate() {
        let prov = match build_provider(target) {
            Ok(p) => p,
            Err(err) => {
                if is_transient_error(&err) && idx + 1 < candidates.len() {
                    let next = &candidates[idx + 1];
                    on_fallback(&target.label(), &next.label(), &err.to_string());
                    prev_kind.get_or_insert_with(|| target.provider.clone());
                    continue;
                }
                return Err(err);
            }
        };

        let next_kind = prov.name().to_string();
        if let Some(ref old_kind) = prev_kind {
            if old_kind != &next_kind {
                crate::sanitize_history_on_provider_switch(
                    &mut active_req.messages,
                    old_kind,
                    &next_kind,
                );
            }
        }

        match prov.chat(&active_req) {
            Ok(resp) => return Ok((resp, target.clone())),
            Err(err) => {
                if is_transient_error(&err) && idx + 1 < candidates.len() {
                    let next = &candidates[idx + 1];
                    on_fallback(&target.label(), &next.label(), &err.to_string());
                    prev_kind = Some(next_kind);
                    continue;
                }
                return Err(err);
            }
        }
    }

    Err(LlmError::new("router: all model candidates exhausted", None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Message, Stop, ToolCall};
    use std::cell::RefCell;
    use std::rc::Rc;

    struct MockProvider {
        kind: String,
        reply: Result<ChatResponse, LlmError>,
        seen: Rc<RefCell<Vec<(String, ChatRequest)>>>,
    }

    impl Provider for MockProvider {
        fn name(&self) -> &str {
            &self.kind
        }

        fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, LlmError> {
            self.seen.borrow_mut().push((self.kind.clone(), req.clone()));
            self.reply.clone()
        }
    }

    fn base_req_with_raw() -> ChatRequest {
        ChatRequest {
            system: "sys".into(),
            messages: vec![
                Message::User("hi".into()),
                Message::Assistant {
                    text: "thinking...".into(),
                    tool_calls: vec![ToolCall {
                        id: "c1".into(),
                        name: "read".into(),
                        args: pjson::parse(r#"{"path":"a.rs"}"#).unwrap(),
                    }],
                    raw: Some(pjson::parse(r#"[{"type":"thinking","signature":"sig-1"}]"#).unwrap()),
                },
            ],
            tools: Vec::new(),
            max_tokens: 1024,
            effort: None,
            thinking: false,
            cache: false,
        }
    }

    #[test]
    fn parses_roles_and_fallback_chains() {
        let mut cfg = BTreeMap::new();
        cfg.insert("models.roles.planner".into(), "anthropic:claude-opus-5-5".into());
        cfg.insert("models.roles.coder".into(), "nim".into());
        cfg.insert(
            "models.fallback.planner".into(),
            "openai:gpt-6.2-astra ; gemini:gemini-4-hydrogen ; anthropic:claude-opus-5-5".into(),
        );

        let rc = RouterConfig::from_config(&cfg);
        assert_eq!(
            rc.roles.get("planner"),
            Some(&ModelTarget {
                provider: "anthropic".into(),
                model: Some("claude-opus-5-5".into()),
            })
        );
        assert_eq!(
            rc.roles.get("coder"),
            Some(&ModelTarget {
                provider: "nim".into(),
                model: None,
            })
        );
        let cands = rc.candidates_for("planner");
        assert_eq!(cands.len(), 3);
        assert_eq!(cands[0].label(), "anthropic:claude-opus-5-5");
        assert_eq!(cands[1].label(), "openai:gpt-6.2-astra");
        assert_eq!(cands[2].label(), "gemini:gemini-4-hydrogen");
    }

    #[test]
    fn transient_error_classification() {
        assert!(is_transient_error(&LlmError::new("openai: HTTP 429: rate limit", None)));
        assert!(is_transient_error(&LlmError::new("anthropic: HTTP 500: server error", None)));
        assert!(is_transient_error(&LlmError::new("gemini: HTTP 503: unavailable", None)));
        assert!(is_transient_error(&LlmError::new("curl failed (exit code: 28): Operation timed out", None)));
        assert!(is_transient_error(&LlmError::new("http://127.0.0.1:8080: connection refused", None)));
        assert!(is_transient_error(&LlmError::new("curl failed (exit code: 7): Failed to connect", None)));
        assert!(is_transient_error(&LlmError::new("curl failed (exit code: 6): Could not resolve host", None)));
        assert!(is_transient_error(&LlmError::new("curl failed (exit code: 52): Empty reply from server", None)));
        assert!(is_transient_error(&LlmError::new("curl exited with status 28", None)));

        assert!(!is_transient_error(&LlmError::new("cloud providers are off: set [cloud] enabled = true", None)));
        assert!(!is_transient_error(&LlmError::new("invalid env_key 'bad key'", None)));
        assert!(!is_transient_error(&LlmError::new("openai: set the OPENAI_API_KEY environment variable", None)));
        assert!(!is_transient_error(&LlmError::new("unknown provider 'bogus'", None)));
        assert!(!is_transient_error(&LlmError::new("invalid model id '../bad'", None)));
        assert!(!is_transient_error(&LlmError::new("openai: HTTP 400: bad request", None)));
        assert!(!is_transient_error(&LlmError::new("openai: HTTP 401: invalid key", None)));
        assert!(!is_transient_error(&LlmError::new("openai: HTTP 403: forbidden", None)));
        assert!(!is_transient_error(&LlmError::new("openai: HTTP 404: not found", None)));
    }

    #[test]
    fn http_500_on_a_falls_back_to_b_stripping_raw_and_invoking_on_fallback() {
        let mut cfg = BTreeMap::new();
        cfg.insert("models.roles.reviewer".into(), "prov_a:model-a".into());
        cfg.insert("models.fallback.reviewer".into(), "prov_b:model-b".into());
        let router = RouterConfig::from_config(&cfg);

        let seen = Rc::new(RefCell::new(Vec::new()));
        let mut fallbacks = Vec::new();
        let req = base_req_with_raw();

        let (resp, used) = router
            .chat_role(
                "reviewer",
                &req,
                |t| match t.provider.as_str() {
                    "prov_a" => Ok(Box::new(MockProvider {
                        kind: "anthropic".into(),
                        reply: Err(LlmError::new("anthropic: HTTP 500: overloaded", None)),
                        seen: Rc::clone(&seen),
                    })),
                    "prov_b" => Ok(Box::new(MockProvider {
                        kind: "gemini".into(),
                        reply: Ok(ChatResponse {
                            text: "from B".into(),
                            tool_calls: Vec::new(),
                            stop: Stop::End,
                            raw: None,
                            usage: None,
                        }),
                        seen: Rc::clone(&seen),
                    })),
                    other => Err(LlmError::new(format!("unknown provider '{other}'"), None)),
                },
                &mut |from, to, reason| {
                    fallbacks.push((from.to_string(), to.to_string(), reason.to_string()));
                },
            )
            .unwrap();

        assert_eq!(resp.text, "from B");
        assert_eq!(used.label(), "prov_b:model-b");
        assert_eq!(fallbacks.len(), 1);
        assert_eq!(fallbacks[0].0, "prov_a:model-a");
        assert_eq!(fallbacks[0].1, "prov_b:model-b");
        assert!(fallbacks[0].2.contains("HTTP 500"));

        let calls = seen.borrow();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].0, "anthropic");
        assert!(matches!(
            &calls[0].1.messages[1],
            Message::Assistant { raw: Some(_), .. }
        ));
        assert_eq!(calls[1].0, "gemini");
        assert!(
            matches!(&calls[1].1.messages[1], Message::Assistant { raw: None, .. }),
            "raw thinking block must be stripped on cross-provider fallback"
        );
    }

    #[test]
    fn non_transient_errors_do_not_fall_back() {
        for err_msg in [
            "openai: HTTP 401: invalid api key",
            "openai: HTTP 400: invalid schema",
            "openai: HTTP 403: forbidden",
            "cloud providers are off: set [cloud] enabled = true in config",
        ] {
            let mut cfg = BTreeMap::new();
            cfg.insert("models.roles.coder".into(), "prov_a:m1".into());
            cfg.insert("models.fallback.coder".into(), "prov_b:m2".into());
            let router = RouterConfig::from_config(&cfg);

            let seen = Rc::new(RefCell::new(Vec::new()));
            let mut fallbacks = Vec::new();

            let err = router
                .chat_role(
                    "coder",
                    &base_req_with_raw(),
                    |t| match t.provider.as_str() {
                        "prov_a" => {
                            if err_msg.contains("cloud providers are off") {
                                Err(LlmError::new(err_msg, None))
                            } else {
                                Ok(Box::new(MockProvider {
                                    kind: "openai".into(),
                                    reply: Err(LlmError::new(err_msg, None)),
                                    seen: Rc::clone(&seen),
                                }))
                            }
                        }
                        "prov_b" => Ok(Box::new(MockProvider {
                            kind: "anthropic".into(),
                            reply: Ok(ChatResponse {
                                text: "should not reach B".into(),
                                tool_calls: Vec::new(),
                                stop: Stop::End,
                                raw: None,
                                usage: None,
                            }),
                            seen: Rc::clone(&seen),
                        })),
                        other => Err(LlmError::new(format!("unknown provider '{other}'"), None)),
                    },
                    &mut |from, to, reason| {
                        fallbacks.push((from.to_string(), to.to_string(), reason.to_string()));
                    },
                )
                .unwrap_err();

            assert_eq!(err.to_string(), err_msg);
            assert!(fallbacks.is_empty(), "must not fall back for {err_msg}");
            assert!(
                !seen.borrow().iter().any(|(k, _)| k == "anthropic"),
                "fallback provider B must not be called for {err_msg}"
            );
        }
    }
}
