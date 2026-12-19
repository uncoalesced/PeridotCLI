// Engineered by uncoalesced
//! Pure-Rust NDJSON JSON-RPC 2.0 ACP v1 stdio server (`peridot --acp`).
//!
//! Handles `initialize`, `session/new`, `session/prompt`, `session/cancel`, and emits
//! `session/update` notifications so IDEs or DeepSeek Harness (`dsh`) can drive Peridot.

use pjson::{obj, Value};
use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// Extract text from ACP v1 `prompt` field: supports plain string OR array of content blocks.
fn extract_prompt_text(params: Option<&Value>) -> String {
    let Some(val) = params.and_then(|p| p.get("prompt")) else {
        return String::new();
    };
    if let Some(s) = val.as_str() {
        return s.to_string();
    }
    if let Some(blocks) = val.as_arr() {
        let mut parts = Vec::new();
        for b in blocks {
            let ty = b.get("type").and_then(Value::as_str).unwrap_or("text");
            if ty == "text" {
                if let Some(t) = b.get("text").and_then(Value::as_str) {
                    parts.push(t);
                }
            }
        }
        return parts.join("\n");
    }
    String::new()
}

pub fn handle_rpc_line<F>(line: &str, mut run_prompt: F) -> Result<Option<Vec<Value>>, String>
where
    F: FnMut(&str, &str) -> Result<String, String>,
{
    let flags = Arc::new(Mutex::new(BTreeMap::<String, Arc<AtomicBool>>::new()));
    handle_rpc_line_with_cancel(line, &flags, |sid, prompt, _cancel| run_prompt(sid, prompt))
}

pub fn handle_rpc_line_with_cancel<F>(
    line: &str,
    cancel_flags: &Arc<Mutex<BTreeMap<String, Arc<AtomicBool>>>>,
    mut run_prompt: F,
) -> Result<Option<Vec<Value>>, String>
where
    F: FnMut(&str, &str, &Arc<AtomicBool>) -> Result<String, String>,
{
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let msg = pjson::parse(trimmed).map_err(|e| format!("invalid JSON-RPC: {e}"))?;
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let method = msg
        .get("method")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "missing JSON-RPC 'method'".to_string())?;
    let params = msg.get("params");

    match method {
        "initialize" => Ok(Some(vec![obj([
            ("jsonrpc", "2.0".into()),
            ("id", id),
            (
                "result",
                obj([
                    ("protocolVersion", Value::Int(1)),
                    (
                        "agentInfo",
                        obj([
                            ("name", "peridot-cli".into()),
                            ("version", env!("CARGO_PKG_VERSION").into()),
                        ]),
                    ),
                    (
                        "agentCapabilities",
                        obj([("sessions", true.into()), ("promptStreaming", false.into())]),
                    ),
                ]),
            ),
        ])])),
        "session/new" => {
            let sid = agent::session::mint_id();
            Ok(Some(vec![obj([
                ("jsonrpc", "2.0".into()),
                ("id", id),
                ("result", obj([("sessionId", sid.into())])),
            ])]))
        }
        "session/cancel" => {
            let sid = params
                .and_then(|p| p.get("sessionId"))
                .and_then(|v| v.as_str())
                .unwrap_or("default");
            if let Ok(map) = cancel_flags.lock() {
                if let Some(flag) = map.get(sid) {
                    flag.store(true, Ordering::SeqCst);
                }
            }
            Ok(Some(vec![obj([
                ("jsonrpc", "2.0".into()),
                ("id", id),
                ("result", obj([("cancelled", true.into())])),
            ])]))
        }
        "session/prompt" => {
            let sid = params
                .and_then(|p| p.get("sessionId"))
                .and_then(|v| v.as_str())
                .unwrap_or("default");
            let text = extract_prompt_text(params);
            let cancel_flag = {
                let mut map = cancel_flags.lock().unwrap_or_else(|e| e.into_inner());
                let entry = map
                    .entry(sid.to_string())
                    .or_insert_with(|| Arc::new(AtomicBool::new(false)));
                entry.store(false, Ordering::SeqCst);
                Arc::clone(entry)
            };
            match run_prompt(sid, &text, &cancel_flag) {
                Ok(reply) => Ok(Some(vec![
                    obj([
                        ("jsonrpc", "2.0".into()),
                        ("method", "session/update".into()),
                        (
                            "params",
                            obj([
                                ("sessionId", sid.into()),
                                ("content", reply.as_str().into()),
                            ]),
                        ),
                    ]),
                    obj([
                        ("jsonrpc", "2.0".into()),
                        ("id", id),
                        ("result", obj([("stopReason", "end_turn".into())])),
                    ]),
                ])),
                Err(e) => Ok(Some(vec![obj([
                    ("jsonrpc", "2.0".into()),
                    ("id", id),
                    (
                        "error",
                        obj([("code", Value::Int(-32000)), ("message", e.into())]),
                    ),
                ])])),
            }
        }
        "shutdown" => Ok(Some(vec![obj([
            ("jsonrpc", "2.0".into()),
            ("id", id),
            ("result", Value::Null),
        ])])),
        other => Ok(Some(vec![obj([
            ("jsonrpc", "2.0".into()),
            ("id", id),
            (
                "error",
                obj([
                    ("code", Value::Int(-32601)),
                    ("message", format!("method not found: {other}").into()),
                ]),
            ),
        ])])),
    }
}

pub fn serve_stdio<R: BufRead, W: Write, F>(reader: R, mut writer: W, mut run_prompt: F) -> Result<(), String>
where
    F: FnMut(&str, &str) -> Result<String, String>,
{
    for line in reader.lines() {
        let line = line.map_err(|e| format!("acp read error: {e}"))?;
        if let Some(messages) = handle_rpc_line(&line, &mut run_prompt)? {
            for m in messages {
                writeln!(writer, "{}", pjson::dumps(&m)).map_err(|e| format!("acp write error: {e}"))?;
            }
            writer.flush().map_err(|e| format!("acp flush error: {e}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn acp_stdio_initialize_and_session_roundtrip() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"session/new","params":{}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"s1","prompt":[{"type":"text","text":"hi"},{"type":"text","text":"there"}]}}"#, "\n",
        );
        let mut out = Vec::new();
        serve_stdio(Cursor::new(input), &mut out, |_sid, p| Ok(format!("echo:{p}"))).unwrap();
        let text = String::from_utf8(out).unwrap();
        let lines: Vec<Value> = text.lines().map(|l| pjson::parse(l).unwrap()).collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(lines[0].get("result").and_then(|r| r.get("protocolVersion")).and_then(|v| v.as_int()), Some(1));
        assert!(lines[1].get("result").and_then(|r| r.get("sessionId")).and_then(|v| v.as_str()).is_some());
        assert_eq!(lines[2].get("method").and_then(|v| v.as_str()), Some("session/update"));
        assert_eq!(lines[2].get("params").and_then(|r| r.get("content")).and_then(|v| v.as_str()), Some("echo:hi\nthere"));
        assert_eq!(lines[3].get("result").and_then(|r| r.get("stopReason")).and_then(|v| v.as_str()), Some("end_turn"));

        let flags = Arc::new(Mutex::new(BTreeMap::new()));
        let flag = Arc::new(AtomicBool::new(false));
        flags.lock().unwrap().insert("s1".into(), Arc::clone(&flag));
        let _ = handle_rpc_line_with_cancel(
            r#"{"jsonrpc":"2.0","id":4,"method":"session/cancel","params":{"sessionId":"s1"}}"#,
            &flags,
            |_, _, _| Ok(String::new()),
        )
        .unwrap();
        assert!(flag.load(Ordering::SeqCst));
    }
}
