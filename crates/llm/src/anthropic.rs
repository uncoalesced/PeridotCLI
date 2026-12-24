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

/// Models that reject thinking whose earlier `system`, `tools` or messages have changed.
/// Peridot changes them (pruning, `/compact`, resume), so the API is told to drop those blocks.
const PRESERVED_THINKING_MODELS: [&str; 9] = [
    "claude-fable-5-2", "claude-fable-5-1", "claude-mythos-5-2", "claude-mythos-5-1", "claude-opus-5-6",
    "claude-opus-5-5", "claude-sonnet-5-6", "claude-sonnet-5-5", "claude-haiku-5-5",
];
pub const BINDING_BETA: &str = "thinking-binding-controls-2026-08-01";

fn preserves_thinking(model: &str) -> bool {
    PRESERVED_THINKING_MODELS.contains(&model)
}

/// Claude 4.5 and older take a token budget. Newer models reject it and take `adaptive`.
/// The older ones also have a 200K context window and mostly reject `effort`.
pub fn takes_budget(model: &str) -> bool {
    ["claude-3", "-4-0", "-4-1", "-4-5", "-4-2025"].iter().any(|m| model.contains(m))
}

fn betas(model: &str) -> String {
    let mut b = Vec::new();
    if uses_fallback(model) {
        b.push(FALLBACK_BETA);
    }
    if preserves_thinking(model) {
        b.push(BINDING_BETA);
    }
    b.join(",")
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
    let marker = || obj([("type", "ephemeral".into())]);
    if req.cache {
        // Automatic caching: the breakpoint follows the end of the growing conversation.
        // shortcut: a turn adding 20+ blocks outruns the API's lookback and misses the history
        // once; add a second breakpoint if wide parallel tool turns show up in usage.
        body.set("cache_control", marker());
    }
    if !req.system.is_empty() {
        if req.cache {
            // A second breakpoint, so tools and system are reused when the history is not.
            let block = obj([("type", "text".into()), ("text", req.system.as_str().into()), ("cache_control", marker())]);
            body.set("system", Value::Arr(vec![block]));
        } else {
            body.set("system", req.system.as_str().into());
        }
    }
    if uses_fallback(model) {
        // On a safety refusal the API reruns the request on a fallback model it picks.
        body.set("fallbacks", "default".into());
    }
    let budgeted = takes_budget(model);
    let effort = req.effort.as_deref().unwrap_or("medium").to_ascii_lowercase();
    let effort = match effort.as_str() {
        // Newer models may think even when not asked to, so "fast" has to ask for the least.
        "fast" | "low" => Some("low"),
        "medium" => Some("medium"),
        "high" => Some("high"),
        "max" | "xhigh" => Some("max"),
        _ => None,
    };
    // A budget needs room under `max_tokens`; adaptive thinking does not.
    let thinking = req.thinking && (!budgeted || req.max_tokens > 1024);
    if thinking && budgeted {
        let raw_budget = match effort.unwrap_or("medium") {
            "low" => 2048,
            "high" => 16384,
            "max" => 32768,
            _ => 8192,
        };
        let budget = raw_budget.min(req.max_tokens - 1024).max(1024);
        body.set("thinking", obj([("type", "enabled".into()), ("budget_tokens", Value::Int(budget))]));
    } else if preserves_thinking(model) {
        // These models think even when `thinking` is left out, so the setting always goes.
        let binding = obj([("prefix_mismatch_behavior", "drop_block".into())]);
        body.set("thinking", obj([("type", "adaptive".into()), ("block_binding", binding)]));
    } else if thinking {
        body.set("thinking", obj([("type", "adaptive".into())]));
    }
    if !budgeted {
        if let Some(e) = effort {
            body.set("output_config", obj([("effort", e.into())]));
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
        let read = opt_u64(u.get("cache_read_input_tokens"));
        let written = opt_u64(u.get("cache_creation_input_tokens"));
        // `input_tokens` counts only what was neither read from nor written to the cache.
        let input = opt_u64(u.get("input_tokens"))
            .map(|n| n.saturating_add(read.unwrap_or(0)).saturating_add(written.unwrap_or(0)));
        let mut usage = build_usage(input, opt_u64(u.get("output_tokens")), read)?;
        usage.cache_write = written;
        Some(usage)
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
        let betas = betas(&self.model);
        if !betas.is_empty() {
            headers.push(("anthropic-beta", &betas));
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
            cache: false,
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
        let thinking = body.get("thinking").unwrap();
        assert_eq!(thinking.get("type").unwrap().as_str(), Some("adaptive"));
        assert!(thinking.get("budget_tokens").is_none());
        assert_eq!(thinking.get("block_binding").unwrap().get("prefix_mismatch_behavior").unwrap().as_str(), Some("drop_block"));
        let mut fast = req();
        fast.effort = Some("fast".into());
        fast.thinking = false;
        // These models think even on "fast", so they need the binding setting and the lowest effort.
        let fast_body = build_body(&fast, "claude-opus-5-5");
        assert!(fast_body.get("thinking").unwrap().get("block_binding").is_some());
        assert_eq!(fast_body.get("output_config").unwrap().get("effort").unwrap().as_str(), Some("low"));
        let unasked = build_body(&fast, "claude-sonnet-5");
        assert!(unasked.get("thinking").is_none());
        assert_eq!(unasked.get("output_config").unwrap().get("effort").unwrap().as_str(), Some("low"));
        assert_eq!(seen.header("anthropic-beta"), Some(format!("{FALLBACK_BETA},{BINDING_BETA}")));
        assert_eq!(betas("claude-haiku-5-5"), BINDING_BETA);
        assert_eq!(betas("claude-haiku-4-5-20251001"), "");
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
    fn cache_markers_only_when_asked() {
        let plain = build_body(&req(), "claude-opus-5-5");
        assert!(plain.get("cache_control").is_none());
        assert_eq!(plain.get("system").unwrap().as_str(), Some("be brief"));
        let mut r = req();
        r.cache = true;
        let b = build_body(&r, "claude-opus-5-5");
        assert!(b.get("cache_control").is_some());
        let system = b.get("system").unwrap().as_arr().unwrap();
        assert_eq!(system.len(), 1);
        assert_eq!(system[0].get("text").unwrap().as_str(), Some("be brief"));
        assert_eq!(system[0].get("cache_control").unwrap().get("type").unwrap().as_str(), Some("ephemeral"));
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
        let b = build_body(&small, "claude-haiku-4-5-20251001");
        assert!(b.get("thinking").is_none(), "a budget needs max_tokens > 1024");
        assert!(b.get("output_config").is_none());
        let adaptive = build_body(&small, "claude-sonnet-5");
        assert_eq!(adaptive.get("thinking").unwrap().get("type").unwrap().as_str(), Some("adaptive"));
        assert_eq!(adaptive.get("output_config").unwrap().get("effort").unwrap().as_str(), Some("max"));

        let mut custom = req();
        custom.max_tokens = 4096;
        custom.effort = Some("bogus".into());
        let b2 = build_body(&custom, "claude-haiku-4-5-20251001");
        assert_eq!(b2.get("thinking").unwrap().get("budget_tokens").unwrap().as_int(), Some(3072));
        assert!(build_body(&custom, "claude-sonnet-5").get("output_config").is_none(), "invalid effort must not be sent verbatim");
        custom.effort = Some("high".into());
        let old = build_body(&custom, "claude-haiku-4-5-20251001");
        assert!(old.get("thinking").is_some());
        assert!(old.get("output_config").is_none(), "Haiku 4.5 rejects effort");
    }

    #[test]
    fn usage_parsing_handles_present_missing_and_negative() {
        let with_usage = r#"{"id":"msg_1","type":"message","role":"assistant","model":"claude-opus-5-5","content":[{"type":"text","text":"hi"}],"stop_reason":"end_turn","usage":{"input_tokens":120,"output_tokens":45,"cache_read_input_tokens":80}}"#;
        let (url, h) = mock::serve_once(200, with_usage);
        let r = Anthropic::new(&url, "claude-opus-5-5", KEY.into()).unwrap().chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r.usage, Some(crate::Usage { input: 200, output: 45, cached_input: Some(80), cache_write: None }));

        let written = r#"{"content":[],"stop_reason":"end_turn","usage":{"input_tokens":3,"output_tokens":1,"cache_read_input_tokens":80,"cache_creation_input_tokens":500}}"#;
        let u = parse_reply(&pjson::parse(written).unwrap()).unwrap().usage.unwrap();
        assert_eq!((u.input, u.cached_input, u.cache_write), (583, Some(80), Some(500)));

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
