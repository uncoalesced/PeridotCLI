//! OpenAI Chat Completions. Used for local llama-server / strata-poly (loopback, no key)
//! and for OpenAI cloud (curl, `Authorization: Bearer`).

use crate::{api_error, build_usage, check_model, http, opt_u64, parse_body, ChatRequest, ChatResponse, LlmError, Message, Provider, Stop, ToolCall};
use pjson::{obj, Value};

pub struct OpenAi {
    name: String,
    base_url: String,
    model: String,
    key: Option<String>,
    use_v2_fields: bool,
}

impl OpenAi {
    pub fn local(name: &str, base_url: &str, model: &str) -> Self {
        OpenAi { name: name.into(), base_url: base_url.trim_end_matches('/').into(), model: model.into(), key: None, use_v2_fields: false }
    }

    pub fn cloud(base_url: &str, model: &str, key: String) -> Result<Self, LlmError> {
        check_model(model)?;
        Ok(OpenAi { name: "openai".into(), base_url: base_url.trim_end_matches('/').into(), model: model.into(), key: Some(key), use_v2_fields: true })
    }

    pub fn nim(base_url: &str, model: &str, key: String) -> Result<Self, LlmError> {
        check_model(model)?;
        Ok(OpenAi { name: "nim".into(), base_url: base_url.trim_end_matches('/').into(), model: model.into(), key: Some(key), use_v2_fields: false })
    }
}

/// Request body. `cloud` picks the current names (`developer`, `max_completion_tokens`);
/// local engines get the long-standing `system` / `max_tokens`.
pub fn build_body(req: &ChatRequest, model: &str, cloud: bool) -> Value {
    let mut msgs = Vec::new();
    if !req.system.is_empty() {
        msgs.push(obj([("role", (if cloud { "developer" } else { "system" }).into()), ("content", req.system.as_str().into())]));
    }
    for m in &req.messages {
        match m {
            Message::User(t) => msgs.push(obj([("role", "user".into()), ("content", t.as_str().into())])),
            Message::UserMultimodal { text, images } => {
                let mut parts = Vec::new();
                if !text.is_empty() {
                    parts.push(obj([("type", "text".into()), ("text", text.as_str().into())]));
                }
                for img in images {
                    let url = format!("data:{};base64,{}", img.mime, img.data_b64);
                    parts.push(obj([
                        ("type", "image_url".into()),
                        ("image_url", obj([("url", url.into())])),
                    ]));
                }
                msgs.push(obj([("role", "user".into()), ("content", Value::Arr(parts))]));
            }
            Message::Assistant { text, tool_calls, .. } => {
                let mut a = obj([
                    ("role", "assistant".into()),
                    ("content", if text.is_empty() { Value::Null } else { text.as_str().into() }),
                ]);
                if !tool_calls.is_empty() {
                    let calls = tool_calls
                        .iter()
                        .map(|c| {
                            let args = match &c.args {
                                Value::Str(raw) => raw.clone(),
                                v => pjson::dumps(v),
                            };
                            obj([
                                ("id", c.id.as_str().into()),
                                ("type", "function".into()),
                                ("function", obj([("name", c.name.as_str().into()), ("arguments", args.into())])),
                            ])
                        })
                        .collect();
                    a.set("tool_calls", Value::Arr(calls));
                }
                msgs.push(a);
            }
            Message::ToolResults(rs) => {
                for r in rs {
                    msgs.push(obj([
                        ("role", "tool".into()),
                        ("tool_call_id", r.id.as_str().into()),
                        ("content", r.content.as_str().into()),
                    ]));
                }
            }
        }
    }
    let mut body = obj([("model", model.into()), ("messages", Value::Arr(msgs))]);
    body.set(if cloud { "max_completion_tokens" } else { "max_tokens" }, Value::Int(req.max_tokens));
    let is_reasoning = {
        let m = model.to_ascii_lowercase();
        m.starts_with("o1")
            || m.starts_with("o3")
            || m.starts_with("o4")
            || m.contains("gpt-5")
            || m.contains("gpt-6")
    };
    if req.thinking {
        let eff = req.effort.as_deref().unwrap_or("medium");
        if cloud && is_reasoning && !eff.eq_ignore_ascii_case("fast") {
            let mapped = match eff.to_ascii_lowercase().as_str() {
                "low" => "low",
                "high" | "max" | "xhigh" => "high",
                _ => "medium",
            };
            body.set("reasoning_effort", mapped.into());
        }
    } else if !cloud {
        body.set("chat_template_kwargs", obj([("enable_thinking", false.into())]));
    }
    if !req.tools.is_empty() {
        let tools = req
            .tools
            .iter()
            .map(|t| {
                obj([
                    ("type", "function".into()),
                    (
                        "function",
                        obj([
                            ("name", t.name.as_str().into()),
                            ("description", t.description.as_str().into()),
                            ("parameters", t.parameters.clone()),
                        ]),
                    ),
                ])
            })
            .collect();
        body.set("tools", Value::Arr(tools));
    }
    body
}

/// Optional pure-std Harmony multi-channel framing stripper for local `gpt-oss` weights.
/// Extracts the `<|channel|>final<|message|>...` body when Harmony channel tokens are present.
pub fn strip_harmony_channels(text: &str) -> String {
    const FINAL_MARKER: &str = "<|channel|>final<|message|>";
    if let Some((_, rest)) = text.rsplit_once(FINAL_MARKER) {
        let end = rest
            .find("<|end|>")
            .or_else(|| rest.find("<|return|>"))
            .unwrap_or(rest.len());
        return rest[..end].trim().to_string();
    }
    text.to_string()
}

pub fn parse_reply(v: &Value) -> Result<ChatResponse, String> {
    let choice = v.get("choices").and_then(|c| c.as_arr()).and_then(|c| c.first()).ok_or("no choices in reply")?;
    let msg = choice.get("message").ok_or("no message in choice")?;
    let raw_text = msg.get("content").and_then(|c| c.as_str()).unwrap_or("");
    let text = strip_harmony_channels(raw_text);
    let mut tool_calls = Vec::new();
    for c in msg.get("tool_calls").and_then(|t| t.as_arr()).map(|a| a.as_slice()).unwrap_or(&[]) {
        let f = c.get("function").ok_or("tool call without function")?;
        let raw = f.get("arguments").and_then(|a| a.as_str()).unwrap_or("{}");
        tool_calls.push(ToolCall {
            id: c.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string(),
            name: f.get("name").and_then(|n| n.as_str()).ok_or("tool call without name")?.to_string(),
            args: parse_tool_args_tolerant(raw),
        });
    }
    let stop = match choice.get("finish_reason").and_then(|f| f.as_str()) {
        Some("tool_calls") => Stop::ToolUse,
        Some("length") => Stop::MaxTokens,
        Some("stop") | None => if tool_calls.is_empty() { Stop::End } else { Stop::ToolUse },
        Some(other) => Stop::Other(other.to_string()),
    };
    let usage = v.get("usage").and_then(|u| {
        build_usage(
            opt_u64(u.get("prompt_tokens")),
            opt_u64(u.get("completion_tokens")),
            opt_u64(u.get("prompt_tokens_details").and_then(|d| d.get("cached_tokens"))),
        )
    });
    Ok(ChatResponse { text, tool_calls, stop, raw: None, usage })
}

/// Tolerantly parse LLM tool-call `arguments` JSON, repairing unescaped
/// backslashes inside strings (common with Windows paths and regexes).
fn parse_tool_args_tolerant(raw: &str) -> Value {
    if let Ok(v) = pjson::parse(raw) {
        return v;
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut out = String::with_capacity(raw.len() + 8);
    let mut in_str = false;
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        if !in_str {
            if ch == '"' {
                in_str = true;
            }
            out.push(ch);
            i += 1;
            continue;
        }
        if ch == '"' {
            in_str = false;
            out.push(ch);
            i += 1;
        } else if ch == '\\' {
            match chars.get(i + 1).copied() {
                Some(next @ ('"' | '\\' | '/' | 'b' | 'f' | 'n' | 'r' | 't')) => {
                    out.push('\\');
                    out.push(next);
                    i += 2;
                }
                Some('u') if chars.get(i + 2..i + 6).is_some_and(|h| h.iter().all(|c| c.is_ascii_hexdigit())) => {
                    out.push('\\');
                    out.push('u');
                    i += 2;
                }
                _ => {
                    out.push_str("\\\\");
                    i += 1;
                }
            }
        } else {
            out.push(ch);
            i += 1;
        }
    }
    pjson::parse(&out).unwrap_or_else(|_| Value::Str(raw.to_string()))
}

impl Provider for OpenAi {
    fn name(&self) -> &str {
        &self.name
    }

    fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, LlmError> {
        let body = pjson::dumps(&build_body(req, &self.model, self.use_v2_fields));
        let url = format!("{}/v1/chat/completions", self.base_url);
        let key = self.key.as_deref();
        let (status, text) = match key {
            Some(k) => http::post_curl(&url, &[("Authorization", &format!("Bearer {k}"))], &body, key)?,
            None => http::post_loopback(&url, &[], &body)?,
        };
        if !(200..300).contains(&status) {
            return Err(api_error(&self.name, status, &text, key));
        }
        let v = parse_body(&self.name, &text, key)?;
        parse_reply(&v).map_err(|e| LlmError::new(format!("{}: {e}", self.name), key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mock, ToolResult, ToolSpec};

    fn req() -> ChatRequest {
        ChatRequest {
            system: "be brief".into(),
            messages: vec![Message::User("read a.txt".into())],
            tools: vec![ToolSpec {
                name: "read".into(),
                description: "Read a file".into(),
                parameters: pjson::parse(r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#).unwrap(),
            }],
            max_tokens: 256,
            effort: None,
            thinking: true,
            cache: false,
        }
    }

    #[test]
    fn local_tool_call_round_trip_over_loopback() {
        let reply = r#"{"id":"c1","object":"chat.completion","choices":[{"index":0,"message":{"role":"assistant","content":null,"tool_calls":[{"id":"call_1","type":"function","function":{"name":"read","arguments":"{\"path\": \"a.txt\"}"}}]},"finish_reason":"tool_calls"}]}"#;
        let (url, h) = mock::serve_once(200, reply);
        let p = OpenAi::local("llama-server", &url, "qwen");
        let r = p.chat(&req()).unwrap();
        let seen = h.join().unwrap();
        assert!(seen.head.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert!(seen.header("authorization").is_none());
        let body = pjson::parse(&seen.body).unwrap();
        assert_eq!(body.get("model").unwrap().as_str(), Some("qwen"));
        assert_eq!(body.get("max_tokens").unwrap().as_int(), Some(256));
        let m0 = &body.get("messages").unwrap().as_arr().unwrap()[0];
        assert_eq!(m0.get("role").unwrap().as_str(), Some("system"));
        let tool = &body.get("tools").unwrap().as_arr().unwrap()[0];
        assert_eq!(tool.get("function").unwrap().get("name").unwrap().as_str(), Some("read"));
        assert_eq!(r.stop, Stop::ToolUse);
        assert_eq!(r.tool_calls[0].id, "call_1");
        assert_eq!(r.tool_calls[0].args.get("path").unwrap().as_str(), Some("a.txt"));
    }

    #[test]
    fn local_http_error_is_reported() {
        let (url, h) = mock::serve_once(500, r#"{"error":{"message":"model not loaded"}}"#);
        let e = OpenAi::local("strata-poly", &url, "m").chat(&req()).unwrap_err();
        h.join().unwrap();
        assert_eq!(e.to_string(), "strata-poly: HTTP 500: model not loaded");
    }

    #[test]
    fn cloud_round_trip_through_curl_with_bearer() {
        const KEY: &str = "sk-test-openai-0000";
        let reply = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"done"},"finish_reason":"stop"}]}"#;
        let (url, h) = mock::serve_once(200, reply);
        let r = OpenAi::cloud(&url, "gpt-6.2-astra", KEY.into()).unwrap().chat(&req()).unwrap();
        let seen = h.join().unwrap();
        assert!(seen.head.starts_with("POST /v1/chat/completions HTTP/1.1"));
        assert_eq!(seen.header("authorization").as_deref(), Some(format!("Bearer {KEY}").as_str()));
        let body = pjson::parse(&seen.body).unwrap();
        assert_eq!(body.get("max_completion_tokens").unwrap().as_int(), Some(256));
        assert_eq!((r.text.as_str(), r.stop), ("done", Stop::End));
        // errors from the cloud never echo the key
        let (url, h) = mock::serve_once(401, &format!(r#"{{"error":{{"message":"bad key {KEY}"}}}}"#));
        let e = OpenAi::cloud(&url, "gpt-6.2-astra", KEY.into()).unwrap().chat(&req()).unwrap_err();
        h.join().unwrap();
        assert!(!e.to_string().contains(KEY) && e.to_string().contains("HTTP 401"), "{e}");
    }

    #[test]
    fn cloud_body_uses_current_names_and_tool_messages() {
        let mut r = req();
        r.messages.push(Message::Assistant {
            text: String::new(),
            tool_calls: vec![ToolCall { id: "call_1".into(), name: "read".into(), args: pjson::parse(r#"{"path":"a.txt"}"#).unwrap() }],
            raw: None,
        });
        r.messages.push(Message::ToolResults(vec![ToolResult { id: "call_1".into(), name: "read".into(), content: "hi".into(), is_error: false }]));
        let b = build_body(&r, "gpt-6.2-astra", true);
        assert!(b.get("max_tokens").is_none());
        assert_eq!(b.get("max_completion_tokens").unwrap().as_int(), Some(256));
        let msgs = b.get("messages").unwrap().as_arr().unwrap();
        assert_eq!(msgs[0].get("role").unwrap().as_str(), Some("developer"));
        assert_eq!(msgs[2].get("content"), Some(&Value::Null));
        let args = msgs[2].get("tool_calls").unwrap().as_arr().unwrap()[0].get("function").unwrap().get("arguments").unwrap();
        assert_eq!(args.as_str(), Some(r#"{"path":"a.txt"}"#));
        assert_eq!(msgs[3].get("role").unwrap().as_str(), Some("tool"));
        assert_eq!(msgs[3].get("tool_call_id").unwrap().as_str(), Some("call_1"));
    }

    #[test]
    fn nim_uses_bearer_with_system_and_max_tokens() {
        const KEY: &str = "nvapi-test-nim-0000";
        let reply = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"nim ok"},"finish_reason":"stop"}]}"#;
        let (url, h) = mock::serve_once(200, reply);
        let r = OpenAi::nim(&url, "meta/llama-3.3-70b-instruct", KEY.into()).unwrap().chat(&req()).unwrap();
        let seen = h.join().unwrap();
        assert_eq!(seen.header("authorization").as_deref(), Some(format!("Bearer {KEY}").as_str()));
        let body = pjson::parse(&seen.body).unwrap();
        assert_eq!(body.get("max_tokens").unwrap().as_int(), Some(256));
        assert!(body.get("max_completion_tokens").is_none());
        let m0 = &body.get("messages").unwrap().as_arr().unwrap()[0];
        assert_eq!(m0.get("role").unwrap().as_str(), Some("system"));
        assert_eq!((r.text.as_str(), r.stop), ("nim ok", Stop::End));

        let (url, h) = mock::serve_once(401, &format!(r#"{{"error":{{"message":"bad key {KEY}"}}}}"#));
        let e = OpenAi::nim(&url, "meta/llama-3.3-70b-instruct", KEY.into()).unwrap().chat(&req()).unwrap_err();
        h.join().unwrap();
        assert!(!e.to_string().contains(KEY) && e.to_string().contains("HTTP 401"), "{e}");
    }

    #[test]
    fn tool_call_repairs_unescaped_backslashes_and_falls_back_on_garbage() {
        let valid = parse_tool_args_tolerant(r#"{"path":"a\\b.txt","n":1}"#);
        assert_eq!(valid.get("path").and_then(|v| v.as_str()), Some(r"a\b.txt"));

        let repaired = parse_tool_args_tolerant(r#"{"path":"E:\Peridot\src\App.rs","re":"\d+"}"#);
        assert_eq!(repaired.get("path").and_then(|v| v.as_str()), Some(r"E:\Peridot\src\App.rs"));
        assert_eq!(repaired.get("re").and_then(|v| v.as_str()), Some(r"\d+"));

        let garbage = parse_tool_args_tolerant("not json at all");
        assert_eq!(garbage, Value::Str("not json at all".into()));

        let mut fast = req();
        fast.thinking = false;
        fast.effort = Some("fast".into());
        let local_fast = build_body(&fast, "qwen", false);
        assert_eq!(local_fast.get("chat_template_kwargs").unwrap().get("enable_thinking"), Some(&Value::Bool(false)));
        let cloud_default = build_body(&req(), "gpt-6.2-astra", true);
        assert_eq!(cloud_default.get("reasoning_effort").unwrap().as_str(), Some("medium"));

        let mut nim_req = req();
        nim_req.effort = Some("medium".into());
        let nim_body = build_body(&nim_req, "meta/llama-3.3-70b-instruct", false);
        assert!(nim_body.get("reasoning_effort").is_none());

        let mut reasoning = req();
        reasoning.effort = Some("max".into());
        let o3_body = build_body(&reasoning, "o3-mini", true);
        assert_eq!(o3_body.get("reasoning_effort").unwrap().as_str(), Some("high"));
    }

    #[test]
    fn usage_parsing_handles_present_missing_and_negative() {
        let with_usage = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":200,"completion_tokens":30,"prompt_tokens_details":{"cached_tokens":50}}}"#;
        let (url, h) = mock::serve_once(200, with_usage);
        let r = OpenAi::local("llama-server", &url, "qwen").chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r.usage, Some(crate::Usage { input: 200, output: 30, cached_input: Some(50), cache_write: None }));

        let without_usage = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}]}"#;
        let (url, h) = mock::serve_once(200, without_usage);
        let r2 = OpenAi::local("llama-server", &url, "qwen").chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r2.usage, None);

        let neg_usage = r#"{"choices":[{"index":0,"message":{"role":"assistant","content":"ok"},"finish_reason":"stop"}],"usage":{"prompt_tokens":-10,"completion_tokens":-3,"prompt_tokens_details":{"cached_tokens":-1}}}"#;
        let (url, h) = mock::serve_once(200, neg_usage);
        let r3 = OpenAi::local("llama-server", &url, "qwen").chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r3.usage, None);
    }
}
