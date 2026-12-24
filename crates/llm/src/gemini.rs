//! Gemini generateContent (`POST /v1beta/models/{model}:generateContent`), through curl.exe.
//! Key goes in the `x-goog-api-key` header, never in the URL. Model turns are replayed
//! verbatim (`raw` parts) so thought signatures survive.
//! Not yet checked live: error JSON shape, and whether functionResponse belongs in a "user"
//! turn (the docs disagree; "user" is used here).

use crate::{api_error, build_usage, check_model, http, opt_u64, parse_body, ChatRequest, ChatResponse, LlmError, Message, Provider, Stop, ToolCall};
use pjson::{obj, Value};

pub struct Gemini {
    base_url: String,
    model: String,
    key: String,
}

impl Gemini {
    pub fn new(base_url: &str, model: &str, key: String) -> Result<Self, LlmError> {
        check_model(model)?;
        let model = model.strip_prefix("models/").unwrap_or(model);
        Ok(Gemini { base_url: base_url.trim_end_matches('/').into(), model: model.into(), key })
    }
}

fn text_part(t: &str) -> Value {
    obj([("text", t.into())])
}

fn supports_thinking_model(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.contains("2.5")
        || m.contains("gemini-3")
        || m.contains("gemini-4")
        || m.contains("hydrogen")
        || m.contains("neon")
        || m.contains("carbon")
        || m.contains("thinking")
}

pub fn build_body(model: &str, req: &ChatRequest) -> Value {
    let mut contents = Vec::new();
    for m in &req.messages {
        match m {
            Message::User(t) => contents.push(obj([("role", "user".into()), ("parts", Value::Arr(vec![text_part(t)]))])),
            Message::UserMultimodal { text, images } => {
                let mut parts = Vec::new();
                if !text.is_empty() {
                    parts.push(text_part(text));
                }
                for img in images {
                    parts.push(obj([(
                        "inlineData",
                        obj([
                            ("mimeType", img.mime.as_str().into()),
                            ("data", img.data_b64.as_str().into()),
                        ]),
                    )]));
                }
                contents.push(obj([("role", "user".into()), ("parts", Value::Arr(parts))]));
            }
            Message::Assistant { text, tool_calls, raw } => {
                let parts = match raw {
                    Some(r) => r.clone(),
                    None => {
                        let mut p = Vec::new();
                        if !text.is_empty() {
                            p.push(text_part(text));
                        }
                        for c in tool_calls {
                            let mut f = obj([("name", c.name.as_str().into()), ("args", c.args.clone())]);
                            if !c.id.is_empty() {
                                f.set("id", c.id.as_str().into());
                            }
                            p.push(obj([("functionCall", f)]));
                        }
                        Value::Arr(p)
                    }
                };
                contents.push(obj([("role", "model".into()), ("parts", parts)]));
            }
            Message::ToolResults(rs) => {
                let parts = rs
                    .iter()
                    .map(|r| {
                        let key = if r.is_error { "error" } else { "result" };
                        let mut f = obj([
                            ("name", r.name.as_str().into()),
                            ("response", obj([(key, r.content.as_str().into())])),
                        ]);
                        if !r.id.is_empty() {
                            f.set("id", r.id.as_str().into());
                        }
                        obj([("functionResponse", f)])
                    })
                    .collect();
                contents.push(obj([("role", "user".into()), ("parts", Value::Arr(parts))]));
            }
        }
    }
    let mut gen_cfg = obj([("maxOutputTokens", Value::Int(req.max_tokens))]);
    if supports_thinking_model(model) && (req.thinking || req.effort.is_some()) {
        let thinking_cfg = if req.thinking {
            let lvl = match req.effort.as_deref().unwrap_or("medium").to_ascii_lowercase().as_str() {
                "low" => "LOW",
                "high" | "max" | "xhigh" => "HIGH",
                _ => "MEDIUM",
            };
            obj([("thinkingLevel", lvl.into())])
        } else {
            obj([("thinkingBudget", Value::Int(0))])
        };
        gen_cfg.set("thinkingConfig", thinking_cfg);
    }
    let mut body = obj([
        ("contents", Value::Arr(contents)),
        ("generationConfig", gen_cfg),
    ]);
    if !req.system.is_empty() {
        body.set("systemInstruction", obj([("parts", Value::Arr(vec![text_part(&req.system)]))]));
    }
    if !req.tools.is_empty() {
        let decls = req
            .tools
            .iter()
            .map(|t| {
                obj([
                    ("name", t.name.as_str().into()),
                    ("description", t.description.as_str().into()),
                    // Standard JSON Schema; `parameters` would need the OpenAPI subset.
                    ("parametersJsonSchema", t.parameters.clone()),
                ])
            })
            .collect();
        body.set("tools", Value::Arr(vec![obj([("functionDeclarations", Value::Arr(decls))])]));
    }
    body
}

pub fn parse_reply(v: &Value) -> Result<ChatResponse, String> {
    let cand = v.get("candidates").and_then(|c| c.as_arr()).and_then(|c| c.first());
    let Some(cand) = cand else {
        let why = v.get("promptFeedback").and_then(|p| p.get("blockReason")).and_then(|b| b.as_str()).unwrap_or("no candidates");
        return Err(format!("no reply: {why}"));
    };
    let parts = cand.get("content").and_then(|c| c.get("parts")).and_then(|p| p.as_arr()).cloned().unwrap_or_default();
    let mut text = String::new();
    let mut tool_calls = Vec::new();
    for p in &parts {
        if p.get("thought").map(|t| t.truthy()).unwrap_or(false) {
            continue;
        }
        if let Some(t) = p.get("text").and_then(|t| t.as_str()) {
            text.push_str(t);
        }
        if let Some(f) = p.get("functionCall") {
            tool_calls.push(ToolCall {
                id: f.get("id").and_then(|i| i.as_str()).unwrap_or("").to_string(),
                name: f.get("name").and_then(|n| n.as_str()).ok_or("functionCall without name")?.to_string(),
                args: f.get("args").cloned().unwrap_or(Value::Obj(Default::default())),
            });
        }
    }
    let stop = match cand.get("finishReason").and_then(|f| f.as_str()) {
        _ if !tool_calls.is_empty() => Stop::ToolUse,
        Some("STOP") | None => Stop::End,
        Some("MAX_TOKENS") => Stop::MaxTokens,
        Some(other) => Stop::Other(other.to_string()),
    };
    let usage = v.get("usageMetadata").and_then(|u| {
        build_usage(
            opt_u64(u.get("promptTokenCount")),
            opt_u64(u.get("candidatesTokenCount")),
            opt_u64(u.get("cachedContentTokenCount")),
        )
    });
    Ok(ChatResponse { text, tool_calls, stop, raw: Some(Value::Arr(parts)), usage })
}

impl Provider for Gemini {
    fn name(&self) -> &str {
        "gemini"
    }

    fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, LlmError> {
        let key = Some(self.key.as_str());
        let body = pjson::dumps(&build_body(&self.model, req));
        let url = format!("{}/v1beta/models/{}:generateContent", self.base_url, self.model);
        let (status, text) = http::post_curl(&url, &[("x-goog-api-key", &self.key)], &body, key)?;
        if !(200..300).contains(&status) {
            return Err(api_error("gemini", status, &text, key));
        }
        let v = parse_body("gemini", &text, key)?;
        parse_reply(&v).map_err(|e| LlmError::new(format!("gemini: {e}"), key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{mock, ToolResult, ToolSpec};

    const KEY: &str = "AIza-test-NOT-A-REAL-KEY";

    fn req() -> ChatRequest {
        ChatRequest {
            system: "be brief".into(),
            messages: vec![Message::User("read a.txt".into())],
            tools: vec![ToolSpec {
                name: "read".into(),
                description: "Read a file".into(),
                parameters: pjson::parse(r#"{"type":"object","properties":{"path":{"type":"string"}}}"#).unwrap(),
            }],
            max_tokens: 512,
            effort: None,
            thinking: true,
            cache: false,
        }
    }

    #[test]
    fn function_call_round_trip_through_curl() {
        let reply = r#"{"candidates":[{"content":{"role":"model","parts":[{"functionCall":{"name":"read","args":{"path":"a.txt"},"id":"fc1"},"thoughtSignature":"abc"}]},"finishReason":"STOP"}]}"#;
        let (url, h) = mock::serve_once(200, reply);
        let r = Gemini::new(&url, "gemini-4-hydrogen", KEY.into()).unwrap().chat(&req()).unwrap();
        let seen = h.join().unwrap();
        assert!(seen.head.starts_with("POST /v1beta/models/gemini-4-hydrogen:generateContent HTTP/1.1"));
        assert!(!seen.head.lines().next().unwrap().contains(KEY), "key must not be in the URL");
        assert_eq!(seen.header("x-goog-api-key").as_deref(), Some(KEY));
        let body = pjson::parse(&seen.body).unwrap();
        assert_eq!(body.get("generationConfig").unwrap().get("maxOutputTokens").unwrap().as_int(), Some(512));
        assert_eq!(
            body.get("generationConfig").unwrap().get("thinkingConfig").unwrap().get("thinkingLevel").unwrap().as_str(),
            Some("MEDIUM")
        );
        let mut fast = req();
        fast.effort = Some("fast".into());
        fast.thinking = false;
        assert_eq!(
            build_body("gemini-4-hydrogen", &fast)
                .get("generationConfig")
                .unwrap()
                .get("thinkingConfig")
                .unwrap()
                .get("thinkingBudget")
                .unwrap()
                .as_int(),
            Some(0)
        );
        assert!(body.get("systemInstruction").is_some());
        assert_eq!(r.stop, Stop::ToolUse);
        assert_eq!(r.tool_calls[0].id, "fc1");

        let mut r2 = req();
        r2.messages.push(r.into_message());
        r2.messages.push(Message::ToolResults(vec![ToolResult { id: "fc1".into(), name: "read".into(), content: "hi".into(), is_error: false }]));
        let b = build_body("gemini-4-hydrogen", &r2);
        let c = b.get("contents").unwrap().as_arr().unwrap();
        assert_eq!(c[1].get("parts").unwrap().as_arr().unwrap()[0].get("thoughtSignature").unwrap().as_str(), Some("abc"));
        let fr = c[2].get("parts").unwrap().as_arr().unwrap()[0].get("functionResponse").unwrap();
        assert_eq!(c[2].get("role").unwrap().as_str(), Some("user"));
        assert_eq!(fr.get("response").unwrap().get("result").unwrap().as_str(), Some("hi"));
        assert_eq!(fr.get("id").unwrap().as_str(), Some("fc1"));
    }

    #[test]
    fn blocked_prompt_is_an_error() {
        let v = pjson::parse(r#"{"promptFeedback":{"blockReason":"SAFETY"}}"#).unwrap();
        assert_eq!(parse_reply(&v).unwrap_err(), "no reply: SAFETY");
    }

    #[test]
    fn non_thinking_model_omits_thinking_config() {
        let mut r = req();
        r.thinking = false;
        r.effort = Some("fast".into());
        let legacy = build_body("gemini-2.0-flash", &r);
        assert!(legacy.get("generationConfig").unwrap().get("thinkingConfig").is_none());

        r.thinking = true;
        r.effort = Some("high".into());
        let pro = build_body("gemini-2.5-pro", &r);
        assert_eq!(
            pro.get("generationConfig")
                .unwrap()
                .get("thinkingConfig")
                .unwrap()
                .get("thinkingLevel")
                .unwrap()
                .as_str(),
            Some("HIGH")
        );
    }

    #[test]
    fn usage_parsing_handles_present_missing_and_negative() {
        let with_usage = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":300,"candidatesTokenCount":60,"cachedContentTokenCount":100}}"#;
        let (url, h) = mock::serve_once(200, with_usage);
        let r = Gemini::new(&url, "gemini-4-hydrogen", KEY.into()).unwrap().chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r.usage, Some(crate::Usage { input: 300, output: 60, cached_input: Some(100), cache_write: None }));

        let without_usage = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"ok"}]},"finishReason":"STOP"}]}"#;
        let (url, h) = mock::serve_once(200, without_usage);
        let r2 = Gemini::new(&url, "gemini-4-hydrogen", KEY.into()).unwrap().chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r2.usage, None);

        let neg_usage = r#"{"candidates":[{"content":{"role":"model","parts":[{"text":"ok"}]},"finishReason":"STOP"}],"usageMetadata":{"promptTokenCount":-1,"candidatesTokenCount":-2,"cachedContentTokenCount":-3}}"#;
        let (url, h) = mock::serve_once(200, neg_usage);
        let r3 = Gemini::new(&url, "gemini-4-hydrogen", KEY.into()).unwrap().chat(&req()).unwrap();
        h.join().unwrap();
        assert_eq!(r3.usage, None);
    }
}
