//! Anthropic Messages API (`POST /v1/messages`), raw HTTP through curl.exe.
//! Headers: `x-api-key`, `anthropic-version`. Assistant `content` is replayed verbatim so
//! thinking blocks go back unchanged, as the API requires.

use crate::defaults::ANTHROPIC_VERSION;
use crate::{api_error, build_usage, check_model, http, opt_u64, parse_body, ChatRequest, ChatResponse, LlmError, Message, Provider, Stop, ToolCall};
use pjson::{obj, Value};

pub struct Anthropic {
    base_url: String,
    model: String,
    key: String,
}

impl Anthropic {
    pub fn new(base_url: &str, model: &str, key: String) -> Result<Self, LlmError> {
        check_model(model)?;
        Ok(Anthropic { base_url: base_url.trim_end_matches('/').into(), model: model.into(), key })
    }
}

/// Models that take server-side refusal fallbacks (`fallbacks: "default"` + beta header).
pub const FALLBACK_MODELS: [&str; 5] = ["claude-opus-5-5", "claude-opus-5", "claude-fable-5-2", "claude-fable-5-1", "claude-sonnet-5-5"];
pub const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

fn uses_fallback(model: &str) -> bool {
    FALLBACK_MODELS.contains(&model)
}

pub fn build_body(req: &ChatRequest, model: &str) -> Value {
    let mut msgs = Vec::new();
    for m in &req.messages {
        match m {
            Message::User(t) => msgs.push(obj([("role", "user".into()), ("content", t.as_str().into())])),
            Message::UserMultimodal { text, images } => {
                let mut blocks = Vec::new();
                for img in images {
                    blocks.push(obj([
                        ("type", "image".into()),
                        (
                            "source",
                            obj([
                                ("type", "base64".into()),
                                ("media_type", img.mime.as_str().into()),
                                ("data", img.data_b64.as_str().into()),
                            ]),
                        ),
                    ]));
                }
                if !text.is_empty() {
                    blocks.push(obj([("type", "text".into()), ("text", text.as_str().into())]));
                }
                msgs.push(obj([("role", "user".into()), ("content", Value::Arr(blocks))]));
            }
            Message::Assistant { text, tool_calls, raw } => {
                let content = match raw {
                    Some(r) => r.clone(),
                    None => {
                        let mut blocks = Vec::new();
                        if !text.is_empty() {
                            blocks.push(obj([("type", "text".into()), ("text", text.as_str().into())]));
                        }
                        for c in tool_calls {
                            blocks.push(obj([
                                ("type", "tool_use".into()),
                                ("id", c.id.as_str().into()),
                                ("name", c.name.as_str().into()),
                                ("input", c.args.clone()),
                            ]));
                        }
                        Value::Arr(blocks)
                    }
                };
                msgs.push(obj([("role", "assistant".into()), ("content", content)]));
            }
            // All results of one turn go back in a single user message.
            Message::ToolResults(rs) => {
                let blocks = rs
                    .iter()
                    .map(|r| {
                        let mut b = obj([
                            ("type", "tool_result".into()),
                            ("tool_use_id", r.id.as_str().into()),
                            ("content", r.content.as_str().into()),
                        ]);
                        if r.is_error {
                            b.set("is_error", true.into());
                        }
                        b
                    })
                    .collect();
                msgs.push(obj([("role", "user".into()), ("content", Value::Arr(blocks))]));
            }
        }
    }
    let mut body = obj([("model", model.into()), ("max_tokens", Value::Int(req.max_tokens)), ("messages", Value::Arr(msgs))]);
    if !req.system.is_empty() {
        body.set("system", req.system.as_str().into());
    }
    if uses_fallback(model) {
        // On a safety refusal the API reruns the request on a fallback model it picks.
        body.set("fallbacks", "default".into());
    }
    if req.thinking && req.max_tokens > 1024 {
        let eff_raw = req.effort.as_deref().unwrap_or("medium");
        let eff = match eff_raw.to_ascii_lowercase().as_str() {
            "low" => Some("low"),
            "medium" => Some("medium"),
            "high" => Some("high"),
            "max" | "xhigh" => Some("max"),
            _ => None,
        };
        let raw_budget = match eff.unwrap_or("medium") {
            "low" => 2048,
            "high" => 16384,
            "max" => 32768,
            _ => 8192,
        };
        let budget = raw_budget.min(req.max_tokens - 1024).max(1024);
        body.set(
            "thinking",
            obj([("type", "enabled".into()), ("budget_tokens", Value::Int(budget))]),
        );
        if let Some(valid_eff) = eff {
            body.set("output_config", obj([("effort", valid_eff.into())]));
        }
    }
    if !req.tools.is_empty() {
        let tools = req
            .tools
            .iter()
            .map(|t| {
                obj([
                    ("name", t.name.as_str().into()),
                    ("description", t.description.as_str().into()),
                    ("input_schema", t.parameters.clone()),
                ])
            })
            .collect();
        body.set("tools", Value::Arr(tools));
    }
    body
}

pub fn parse_reply(v: &Value) -> Result<ChatResponse, String> {
    let content = v.get("content").and_then(|c| c.as_arr()).ok_or("no content in reply")?;
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for b in content {
        match b.get("type").and_then(|t| t.as_str()) {
            Some("text") => text.push_str(b.get("text").and_then(|t| t.as_str()).unwrap_or("")),
            Some("tool_use") => tool_calls.push(ToolCall {
                id: b.get("id").and_then(|i| i.as_str()).ok_or("tool_use without id")?.to_string(),
                name: b.get("name").and_then(|n| n.as_str()).ok_or("tool_use without name")?.to_string(),
                args: b.get("input").cloned().unwrap_or(Value::Obj(Default::default())),
            }),
            _ => {} // thinking and other blocks: kept in `raw`, not shown
        }
    }
    let stop = match v.get("stop_reason").and_then(|s| s.as_str()) {
        Some("end_turn") | Some("stop_sequence") => Stop::End,
        Some("tool_use") => Stop::ToolUse,
        Some("max_tokens") => Stop::MaxTokens,
        Some(other) => Stop::Other(other.to_string()),
        None => Stop::Other("missing stop_reason".into()),
    };
    let usage = v.get("usage").and_then(|u| {
        build_usage(
            opt_u64(u.get("input_tokens")),
            opt_u64(u.get("output_tokens")),
            opt_u64(u.get("cache_read_input_tokens")),
        )
    });
    Ok(ChatResponse { text, tool_calls, stop, raw: Some(Value::Arr(content.clone())), usage })
}

impl Provider for Anthropic {
    fn name(&self) -> &str {
        "anthropic"
    }

    fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, LlmError> {
        let key = Some(self.key.as_str());
        let body = pjson::dumps(&build_body(req, &self.model));
        let url = format!("{}/v1/messages", self.base_url);
        let mut headers = vec![("x-api-key", self.key.as_str()), ("anthropic-version", ANTHROPIC_VERSION)];
        if uses_fallback(&self.model) {
            headers.push(("anthropic-beta", FALLBACK_BETA));
        }
        let (status, text) = http::post_curl(&url, &headers, &body, key)?;
        if !(200..300).contains(&status) {
            return Err(api_error("anthropic", status, &text, key));
        }
        let v = parse_body("anthropic", &text, key)?;
        parse_reply(&v).map_err(|e| LlmError::new(format!("anthropic: {e}"), key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mock, ToolResult, ToolSpec};

    const KEY: &str = "sk-ant-test-NOT-A-REAL-KEY-42";

    fn req() -> ChatRequest {
        ChatRequest {
            system: "be brief".into(),
            messages: vec![Message::User("read a.txt".into())],
            tools: vec![ToolSpec {
                name: "read".into(),
                description: "Read a file".into(),
                parameters: pjson::parse(r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#).unwrap(),
            }],
            max_tokens: 4096,
            effort: None,
            thinking: true,
        }
    }

    #[test]
    fn tool_use_round_trip_through_curl() {
        let reply = r#"{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{"type":"thinking","thinking":"","signature":"sig"},{"type":"text","text":"Reading."},{"type":"tool_use","id":"toolu_1","name":"read","input":{"path":"a.txt"}}],"stop_reason":"tool_use"}"#;
        let (url, h) = mock::serve_once(200, reply);
        let p = Anthropic::new(&url, "claude-opus-5-5", KEY.into()).unwrap();
        let r = p.chat(&req()).unwrap();
        let seen = h.join().unwrap();
        assert!(seen.head.starts_with("POST /v1/messages HTTP/1.1"));
        assert_eq!(seen.header("x-api-key").as_deref(), Some(KEY));
        assert_eq!(seen.header("anthropic-version").as_deref(), Some(ANTHROPIC_VERSION));
        let body = pjson::parse(&seen.body).unwrap();
        assert_eq!(body.get("model").unwrap().as_str(), Some("claude-opus-5-5"));
        assert_eq!(body.get("system").unwrap().as_str(), Some("be brief"));
        assert_eq!(body.get("max_tokens").unwrap().as_int(), Some(4096));
        assert_eq!(body.get("thinking").unwrap().get("type").unwrap().as_str(), Some("enabled"));
        let mut fast = req();
        fast.effort = Some("fast".into());
        fast.thinking = false;
        assert!(build_body(&fast, "claude-opus-5-5").get("thinking").is_none());
        assert_eq!(seen.header("anthropic-beta").as_deref(), Some(FALLBACK_BETA));
        assert_eq!(body.get("fallbacks").unwrap().as_str(), Some("default"));
        assert!(build_body(&req(), "claude-haiku-5-5").get("fallbacks").is_none());
        assert!(body.get("tools").unwrap().as_arr().unwrap()[0].get("input_schema").is_some());
        assert_eq!(r.stop, Stop::ToolUse);
        assert_eq!(r.text, "Reading.");
        assert_eq!(r.tool_calls[0], ToolCall { id: "toolu_1".into(), name: "read".into(), args: pjson::parse(r#"{"path":"a.txt"}"#).unwrap() });

        // Next turn replays the thinking block verbatim and sends results as tool_result.
        let mut r2 = req();
        r2.messages.push(r.into_message());
        r2.messages.push(Message::ToolResults(vec![ToolResult { id: "toolu_1".into(), name: "read".into(), content: "nope".into(), is_error: true }]));
        let b = build_body(&r2, "claude-opus-5-5");
        let msgs = b.get("messages").unwrap().as_arr().unwrap();
        assert_eq!(msgs[1].get("content").unwrap().as_arr().unwrap()[0].get("type").unwrap().as_str(), Some("thinking"));
        let tr = &msgs[2].get("content").unwrap().as_arr().unwrap()[0];
        assert_eq!(tr.get("tool_use_id").unwrap().as_str(), Some("toolu_1"));
        assert_eq!(tr.get("is_error"), Some(&Value::Bool(true)));
    }

    #[test]
    fn api_error_never_shows_key() {
        let (url, h) = mock::serve_once(401, &format!(r#"{{"type":"error","error":{{"type":"authentication_error","message":"invalid x-api-key {KEY}"}}}}"#));
        let e = Anthropic::new(&url, "claude-opus-5-5", KEY.into()).unwrap().chat(&req()).unwrap_err();
        h.join().unwrap();
        assert!(e.to_string().starts_with("anthropic: HTTP 401: invalid x-api-key"));
        assert!(!e.to_string().contains(KEY));
        assert!(!format!("{e:?}").contains(KEY));
    }

    #[test]
    fn budget_guard_and_effort_whitelist() {
        let mut small = req();
        small.max_tokens = 1024;
        small.effort = Some("xhigh".into());
        let b = build_body(&small, "claude-opus-5-5");
        assert!(b.get("thinking").is_none(), "thinking must be omitted when max_tokens <= 1024");
        assert!(b.get("output_config").is_none());

        let mut custom = req();
        custom.max_tokens = 4096;
        custom.effort = Some("bogus".into());
        let b2 = build_body(&custom, "claude-opus-5-5");
        assert_eq!(b2.get("thinking").unwrap().get("budget_tokens").unwrap().as_int(), Some(3072));
        assert!(b2.get("output_config").is_none(), "invalid effort must not be sent verbatim");
    }

    #[test]
    fn usage_parsing_handles_present_missing_and_negative() {
        let with_usage = r#"{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":120,"output_tokens":45,"cache_read_input_tokens":80}}"#;
        let (url, h) = mock::serve_once(200, with_usage);
        let r = Anthropic::new(&url, "claude-opus-5-5", KEY.into()).unwrap().chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r.usage, Some(crate::Usage { input: 120, output: 45, cached_input: Some(80) }));

        let without_usage = r#"{"id":"msg_2","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn"}"#;
        let (url, h) = mock::serve_once(200, without_usage);
        let r2 = Anthropic::new(&url, "claude-opus-5-5", KEY.into()).unwrap().chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r2.usage, None);

        let neg_usage = r#"{"id":"msg_3","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":-5,"output_tokens":-1,"cache_read_input_tokens":-2}}"#;
        let (url, h) = mock::serve_once(200, neg_usage);
        let r3 = Anthropic::new(&url, "claude-opus-5-5", KEY.into()).unwrap().chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r3.usage, None);
    }
}
