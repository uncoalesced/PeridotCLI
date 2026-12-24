// Engineered by uncoalesced
//! Opt-in, local, secret-redacted execution flight recorder (`<data_dir>/traces/<run-id>.trace.jsonl`).

use pjson::{obj, Value};
use std::collections::BTreeMap;
use std::cell::RefCell;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_DETAIL_BYTES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraceConfig {
    pub enabled: bool,
    pub redact: bool,
}

impl Default for TraceConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            redact: true,
        }
    }
}

impl TraceConfig {
    pub fn from_config(cfg: &BTreeMap<String, String>) -> Self {
        let mut out = Self::default();
        if let Some(v) = cfg.get("trace.enabled") {
            out.enabled = v.trim().eq_ignore_ascii_case("true");
        }
        if let Some(v) = cfg.get("trace.redact") {
            out.redact = !v.trim().eq_ignore_ascii_case("false");
        }
        out
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TraceMeta {
    pub provider: String,
    pub model: String,
    pub effort: Option<String>,
    pub parent_run_id: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn traces_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("traces")
}

pub fn trace_path(traces_dir: &Path, run_id: &str) -> Result<PathBuf, String> {
    crate::session::check_id(run_id)?;
    Ok(traces_dir.join(format!("{run_id}.trace.jsonl")))
}

/// Deterministic SHA-256 digest of the pruned system prompt + serialized messages.
pub fn compute_context_sha256(req: &llm::ChatRequest) -> String {
    let msgs_json = Value::Arr(req.messages.iter().map(|m| m.to_json()).collect());
    let payload = format!("{}\n{}", req.system, pjson::dumps(&msgs_json));
    tools::sha256::sha256_hex(payload.as_bytes())
}

fn usage_json(usage: Option<llm::Usage>) -> Value {
    match usage {
        Some(u) => obj([
            ("input", Value::Int(u.input as i64)),
            ("output", Value::Int(u.output as i64)),
            (
                "cached_input",
                u.cached_input
                    .map(|c| Value::Int(c as i64))
                    .unwrap_or(Value::Null),
            ),
            (
                "cache_write",
                u.cache_write
                    .map(|c| Value::Int(c as i64))
                    .unwrap_or(Value::Null),
            ),
        ]),
        None => Value::Null,
    }
}

fn opt_str_val(s: Option<&str>) -> Value {
    s.map(Value::from).unwrap_or(Value::Null)
}

#[derive(Debug)]
pub struct TraceRecorder {
    path: PathBuf,
    run_id: String,
    redact: bool,
    secret_vars: Vec<String>,
    seq: RefCell<u64>,
    decisions: RefCell<Vec<(String, tools::DecisionOutcome)>>,
    meta: RefCell<TraceMeta>,
}

struct RecordFields<'a> {
    kind: &'a str,
    meta: Option<&'a TraceMeta>,
    turn: Option<usize>,
    context_sha256: Option<&'a str>,
    tool: Option<&'a str>,
    decision: Option<&'a str>,
    duration_ms: Option<u64>,
    exit_code: Option<i32>,
    usage: Option<llm::Usage>,
    verify_state: Option<&'a str>,
    detail: Option<&'a str>,
    error: Option<&'a str>,
    from: Option<&'a str>,
    to: Option<&'a str>,
}

impl TraceRecorder {
    pub fn new(
        traces_dir: &Path,
        run_id: &str,
        meta: TraceMeta,
        redact: bool,
        secret_vars: Vec<String>,
    ) -> Result<Self, String> {
        let path = trace_path(traces_dir, run_id)?;
        fs::create_dir_all(traces_dir)
            .map_err(|e| format!("{}: {e}", tools::show(traces_dir)))?;
        let existing_lines = fs::read_to_string(&path)
            .map(|s| s.lines().filter(|l| !l.trim().is_empty()).count() as u64)
            .unwrap_or(0);
        Ok(Self {
            path,
            run_id: run_id.to_string(),
            redact,
            secret_vars,
            seq: RefCell::new(existing_lines),
            decisions: RefCell::new(Vec::new()),
            meta: RefCell::new(meta),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn run_id(&self) -> &str {
        &self.run_id
    }

    pub fn set_meta(&self, meta: TraceMeta) {
        *self.meta.borrow_mut() = meta;
    }

    pub fn push_decision(&self, tool: &str, outcome: tools::DecisionOutcome) {
        self.decisions.borrow_mut().push((tool.to_string(), outcome));
    }

    pub fn clear_decisions(&self) {
        self.decisions.borrow_mut().clear();
    }

    pub fn pop_decision_for(&self, tool: &str) -> Option<tools::DecisionOutcome> {
        let mut list = self.decisions.borrow_mut();
        if let Some(pos) = list.iter().rposition(|(t, _)| t == tool) {
            let (_, outcome) = list.remove(pos);
            Some(outcome)
        } else {
            None
        }
    }

    fn sanitize(&self, text: &str) -> String {
        let scrubbed = if self.redact {
            crate::learning::redact_with_env_secrets(text, &self.secret_vars)
        } else {
            text.to_string()
        };
        crate::truncate_utf8(scrubbed, MAX_DETAIL_BYTES, "...[truncated]")
    }

    fn append_record(&self, fields: RecordFields<'_>) {
        let stored_meta = self.meta.borrow().clone();
        let m = fields.meta.unwrap_or(&stored_meta);
        let mut seq_guard = self.seq.borrow_mut();
        *seq_guard += 1;
        let seq = *seq_guard;

        let mut obj_val = obj([
            ("seq", Value::Int(seq as i64)),
            ("ts_ms", Value::Int(now_ms() as i64)),
            ("run_id", self.run_id.as_str().into()),
            ("parent_run_id", opt_str_val(m.parent_run_id.as_deref())),
            ("kind", fields.kind.into()),
            ("context_sha256", opt_str_val(fields.context_sha256)),
            ("provider", m.provider.as_str().into()),
            ("model", m.model.as_str().into()),
            ("effort", opt_str_val(m.effort.as_deref())),
            ("tool", opt_str_val(fields.tool)),
            ("decision", opt_str_val(fields.decision)),
            (
                "duration_ms",
                fields
                    .duration_ms
                    .map(|d| Value::Int(d as i64))
                    .unwrap_or(Value::Null),
            ),
            (
                "exit_code",
                fields
                    .exit_code
                    .map(|c| Value::Int(c as i64))
                    .unwrap_or(Value::Null),
            ),
            ("usage", usage_json(fields.usage)),
            ("verify_state", opt_str_val(fields.verify_state)),
        ]);

        if let Some(turn) = fields.turn {
            obj_val.set("turn", Value::Int(turn as i64));
        }
        if let Some(detail) = fields.detail {
            let clean = self.sanitize(detail);
            obj_val.set("detail", clean.as_str().into());
        }
        if let Some(err) = fields.error {
            let clean = self.sanitize(err);
            obj_val.set("error", clean.as_str().into());
        }
        if let Some(from) = fields.from {
            let clean = self.sanitize(from);
            obj_val.set("from", clean.as_str().into());
        }
        if let Some(to) = fields.to {
            let clean = self.sanitize(to);
            obj_val.set("to", clean.as_str().into());
        }

        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.path) {
            let _ = writeln!(f, "{}", pjson::dumps(&obj_val));
        }
    }

    pub fn record_turn_start(&self, meta: Option<&TraceMeta>, turn: usize, context_sha256: &str) {
        self.append_record(RecordFields {
            kind: "turn_start",
            meta,
            turn: Some(turn),
            context_sha256: Some(context_sha256),
            tool: None,
            decision: None,
            duration_ms: None,
            exit_code: None,
            usage: None,
            verify_state: None,
            detail: None,
            error: None,
            from: None,
            to: None,
        });
    }

    pub fn record_model_call(
        &self,
        meta: Option<&TraceMeta>,
        turn: usize,
        context_sha256: &str,
        duration_ms: u64,
        usage: Option<llm::Usage>,
    ) {
        self.append_record(RecordFields {
            kind: "model_call",
            meta,
            turn: Some(turn),
            context_sha256: Some(context_sha256),
            tool: None,
            decision: None,
            duration_ms: Some(duration_ms),
            exit_code: None,
            usage,
            verify_state: None,
            detail: None,
            error: None,
            from: None,
            to: None,
        });
    }

    pub fn record_fallback(&self, from: &str, to: &str, reason: &str) {
        self.append_record(RecordFields {
            kind: "fallback",
            meta: None,
            turn: None,
            context_sha256: None,
            tool: None,
            decision: None,
            duration_ms: None,
            exit_code: None,
            usage: None,
            verify_state: None,
            detail: Some(reason),
            error: None,
            from: Some(from),
            to: Some(to),
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_tool_call(
        &self,
        meta: Option<&TraceMeta>,
        turn: usize,
        tool: &str,
        decision: &str,
        duration_ms: u64,
        exit_code: Option<i32>,
        detail: Option<&str>,
        error: Option<&str>,
    ) {
        self.append_record(RecordFields {
            kind: "tool_call",
            meta,
            turn: Some(turn),
            context_sha256: None,
            tool: Some(tool),
            decision: Some(decision),
            duration_ms: Some(duration_ms),
            exit_code,
            usage: None,
            verify_state: None,
            detail,
            error,
            from: None,
            to: None,
        });
    }

    pub fn record_verify(
        &self,
        meta: Option<&TraceMeta>,
        turn: usize,
        verify_state: &str,
        duration_ms: u64,
        detail: Option<&str>,
    ) {
        self.append_record(RecordFields {
            kind: "verify",
            meta,
            turn: Some(turn),
            context_sha256: None,
            tool: None,
            decision: None,
            duration_ms: Some(duration_ms),
            exit_code: None,
            usage: None,
            verify_state: Some(verify_state),
            detail,
            error: None,
            from: None,
            to: None,
        });
    }

    pub fn record_turn_end(
        &self,
        meta: Option<&TraceMeta>,
        turn: usize,
        duration_ms: u64,
        detail: Option<&str>,
    ) {
        self.append_record(RecordFields {
            kind: "turn_end",
            meta,
            turn: Some(turn),
            context_sha256: None,
            tool: None,
            decision: None,
            duration_ms: Some(duration_ms),
            exit_code: None,
            usage: None,
            verify_state: None,
            detail,
            error: None,
            from: None,
            to: None,
        });
    }

    pub fn record_error(
        &self,
        meta: Option<&TraceMeta>,
        turn: Option<usize>,
        context_sha256: Option<&str>,
        duration_ms: Option<u64>,
        verify_state: Option<&str>,
        error: &str,
    ) {
        self.append_record(RecordFields {
            kind: "error",
            meta,
            turn,
            context_sha256,
            tool: None,
            decision: None,
            duration_ms,
            exit_code: None,
            usage: None,
            verify_state,
            detail: None,
            error: Some(error),
            from: None,
            to: None,
        });
    }
}

pub fn read_trace_lines(traces_dir: &Path, run_id: &str) -> Result<Vec<Value>, String> {
    let path = trace_path(traces_dir, run_id)?;
    let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", tools::show(&path)))?;
    text.lines()
        .filter(|l| !l.trim().is_empty())
        .enumerate()
        .map(|(i, l)| pjson::parse(l).map_err(|e| format!("{} line {}: {e}", tools::show(&path), i + 1)))
        .collect()
}

fn redact_value(v: &Value, secret_var_names: &[String]) -> Value {
    match v {
        Value::Str(s) => Value::Str(crate::learning::redact_with_env_secrets(s, secret_var_names)),
        Value::Arr(arr) => Value::Arr(
            arr.iter()
                .map(|x| redact_value(x, secret_var_names))
                .collect(),
        ),
        Value::Obj(map) => {
            let mut out = BTreeMap::new();
            for (k, val) in map {
                out.insert(k.clone(), redact_value(val, secret_var_names));
            }
            Value::Obj(out)
        }
        other => other.clone(),
    }
}

/// Export trace entries as redacted JSONL, scrubbing secret shapes and env secrets even if recorded with `redact = false`.
pub fn export_trace_jsonl(entries: &[Value], secret_var_names: &[String]) -> String {
    let mut out = String::new();
    for entry in entries {
        let clean = redact_value(entry, secret_var_names);
        out.push_str(&pjson::dumps(&clean));
        out.push('\n');
    }
    out
}

pub fn format_timeline(entries: &[Value]) -> String {
    if entries.is_empty() {
        return "(empty trace)".to_string();
    }
    let run_id = entries
        .first()
        .and_then(|e| e.get("run_id"))
        .and_then(|v| v.as_str())
        .unwrap_or("unknown");
    let first_ts = entries
        .first()
        .and_then(|e| e.get("ts_ms"))
        .and_then(|v| v.as_int())
        .unwrap_or(0);

    let mut lines = Vec::with_capacity(entries.len() + 1);
    lines.push(format!("trace {run_id} ({} events)", entries.len()));

    for entry in entries {
        let seq = entry.get("seq").and_then(|v| v.as_int()).unwrap_or(0);
        let ts = entry.get("ts_ms").and_then(|v| v.as_int()).unwrap_or(first_ts);
        let delta_ms = ts.saturating_sub(first_ts);
        let kind = entry.get("kind").and_then(|v| v.as_str()).unwrap_or("?");
        let turn_tag = entry
            .get("turn")
            .and_then(|v| v.as_int())
            .map(|t| format!(" t{t}"))
            .unwrap_or_default();

        let body = match kind {
            "turn_start" => {
                let prov = entry.get("provider").and_then(|v| v.as_str()).unwrap_or("");
                let model = entry.get("model").and_then(|v| v.as_str()).unwrap_or("");
                let sha = entry
                    .get("context_sha256")
                    .and_then(|v| v.as_str())
                    .map(|s| s.chars().take(12).collect::<String>())
                    .unwrap_or_default();
                let effort = entry
                    .get("effort")
                    .and_then(|v| v.as_str())
                    .map(|e| format!(" effort={e}"))
                    .unwrap_or_default();
                format!("{prov}/{model}{effort} ctx={sha}")
            }
            "model_call" => {
                let prov = entry.get("provider").and_then(|v| v.as_str()).unwrap_or("");
                let model = entry.get("model").and_then(|v| v.as_str()).unwrap_or("");
                let dur = entry.get("duration_ms").and_then(|v| v.as_int()).unwrap_or(0);
                let usage_str = entry
                    .get("usage")
                    .filter(|u| !matches!(u, Value::Null))
                    .map(|u| {
                        let inp = u.get("input").and_then(|x| x.as_int()).unwrap_or(0);
                        let out = u.get("output").and_then(|x| x.as_int()).unwrap_or(0);
                        let cached = u
                            .get("cached_input")
                            .and_then(|x| x.as_int())
                            .map(|c| format!(" cached={c}"))
                            .unwrap_or_default();
                        let written = u
                            .get("cache_write")
                            .and_then(|x| x.as_int())
                            .map(|c| format!(" cache_write={c}"))
                            .unwrap_or_default();
                        format!(" in={inp} out={out}{cached}{written}")
                    })
                    .unwrap_or_default();
                format!("{prov}/{model} ({dur}ms){usage_str}")
            }
            "fallback" => {
                let from = entry.get("from").and_then(|v| v.as_str()).unwrap_or("?");
                let to = entry.get("to").and_then(|v| v.as_str()).unwrap_or("?");
                let detail = entry
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .map(|d| format!(" ({})", one_line_preview(d, 120)))
                    .unwrap_or_default();
                format!("{from} -> {to}{detail}")
            }
            "tool_call" => {
                let tool = entry.get("tool").and_then(|v| v.as_str()).unwrap_or("?");
                let decision = entry.get("decision").and_then(|v| v.as_str()).unwrap_or("?");
                let dur = entry.get("duration_ms").and_then(|v| v.as_int()).unwrap_or(0);
                let exit = entry
                    .get("exit_code")
                    .and_then(|v| v.as_int())
                    .map(|c| format!(" exit={c}"))
                    .unwrap_or_default();
                let err = entry
                    .get("error")
                    .and_then(|v| v.as_str())
                    .map(|e| format!(" err={}", one_line_preview(e, 100)))
                    .unwrap_or_default();
                let detail = if err.is_empty() {
                    entry
                        .get("detail")
                        .and_then(|v| v.as_str())
                        .map(|d| format!(" {}", one_line_preview(d, 100)))
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                format!("{tool} decision={decision}{exit} ({dur}ms){err}{detail}")
            }
            "verify" => {
                let state = entry
                    .get("verify_state")
                    .and_then(|v| v.as_str())
                    .unwrap_or("?");
                let dur = entry.get("duration_ms").and_then(|v| v.as_int()).unwrap_or(0);
                let detail = entry
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .map(|d| format!(" {}", one_line_preview(d, 120)))
                    .unwrap_or_default();
                format!("state={state} ({dur}ms){detail}")
            }
            "turn_end" => {
                let dur = entry.get("duration_ms").and_then(|v| v.as_int()).unwrap_or(0);
                let detail = entry
                    .get("detail")
                    .and_then(|v| v.as_str())
                    .map(|d| format!(" {d}"))
                    .unwrap_or_default();
                format!("({dur}ms){detail}")
            }
            "error" => {
                let err = entry
                    .get("error")
                    .and_then(|v| v.as_str())
                    .unwrap_or("error");
                one_line_preview(err, 160)
            }
            _ => String::new(),
        };

        lines.push(format!(
            "  #{seq:<3} +{delta_ms:>5}ms  {kind:<10}{turn_tag}  {body}"
        ));
    }

    lines.join("\n")
}

fn one_line_preview(s: &str, max_chars: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = flat.chars().take(max_chars).collect();
    if flat.chars().count() > max_chars {
        out.push_str("...");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = tools::test_scratch_dir(name);
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn trace_config_defaults_and_id_validation() {
        let def = TraceConfig::from_config(&BTreeMap::new());
        assert!(!def.enabled);
        assert!(def.redact);

        let mut cfg = BTreeMap::new();
        cfg.insert("trace.enabled".into(), "true".into());
        cfg.insert("trace.redact".into(), "false".into());
        let parsed = TraceConfig::from_config(&cfg);
        assert!(parsed.enabled);
        assert!(!parsed.redact);

        let dir = scratch("trace-bad-id");
        assert!(TraceRecorder::new(&dir, "../escape", TraceMeta::default(), true, vec![]).is_err());
        assert!(read_trace_lines(&dir, "BAD_ID").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_scrubs_secrets_even_when_recorded_unredacted_and_formats_timeline() {
        let dir = scratch("trace-export-scrub");
        let tdir = traces_dir(&dir);
        std::env::set_var("PERIDOT_TEST_TRACE_SECRET", "top-secret-env-val-77");
        let secret_vars = vec!["PERIDOT_TEST_TRACE_SECRET".to_string()];
        let meta = TraceMeta {
            provider: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            effort: Some("high".into()),
            parent_run_id: None,
        };
        let rec = TraceRecorder::new(&tdir, "abc-0001", meta.clone(), false, secret_vars.clone()).unwrap();
        rec.record_turn_start(Some(&meta), 1, "deadbeef12345678");
        rec.record_model_call(
            Some(&meta),
            1,
            "deadbeef12345678",
            42,
            Some(llm::Usage {
                input: 120,
                output: 15,
                cached_input: Some(30),
                cache_write: None,
            }),
        );
        rec.record_fallback("anthropic:a", "openai:b", "Bearer secret-tok-999");
        rec.record_tool_call(
            Some(&meta),
            1,
            "bash",
            "ask_yes",
            12,
            Some(0),
            Some("keys: sk-ant-1234567890 nvapi-abcdef123 AIzaSyKey999 ghp_abcdef012345 top-secret-env-val-77"),
            None,
        );
        rec.record_verify(Some(&meta), 1, "VERIFIED", 8, Some("1 passed"));
        rec.record_turn_end(Some(&meta), 1, 70, Some("completed"));

        let entries = read_trace_lines(&tdir, "abc-0001").unwrap();
        assert_eq!(entries.len(), 6);
        let raw_file = fs::read_to_string(rec.path()).unwrap();
        assert!(raw_file.contains("sk-ant-1234567890"), "redact=false should keep raw on disk");

        let exported = export_trace_jsonl(&entries, &secret_vars);
        std::env::remove_var("PERIDOT_TEST_TRACE_SECRET");
        for leaked in [
            "secret-tok-999",
            "sk-ant-1234567890",
            "nvapi-abcdef123",
            "AIzaSyKey999",
            "ghp_abcdef012345",
            "top-secret-env-val-77",
        ] {
            assert!(!exported.contains(leaked), "export leaked {leaked}:\n{exported}");
        }
        assert!(exported.contains("Bearer ***"));

        let tl = format_timeline(&entries);
        assert!(tl.contains("trace abc-0001 (6 events)"), "{tl}");
        assert!(tl.contains("turn_start") && tl.contains("model_call") && tl.contains("fallback") && tl.contains("tool_call") && tl.contains("verify") && tl.contains("turn_end"), "{tl}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn traces_sibling_dir_does_not_affect_sessions_list_or_search() {
        let data = scratch("trace-sibling-isolation");
        let sessions = data.join("sessions");
        let traces = traces_dir(&data);
        let mut s = crate::session::Session::create(&sessions, "openai", "gpt-6.2-astra", &data).unwrap();
        s.append(&llm::Message::User("needle-alpha session text".into()))
            .unwrap();

        let rec = TraceRecorder::new(&traces, "beef-1234", TraceMeta::default(), true, vec![]).unwrap();
        rec.record_turn_start(None, 1, "0000");
        rec.record_tool_call(
            None,
            1,
            "read",
            "allow",
            1,
            None,
            Some("needle-alpha trace text"),
            None,
        );

        let listed = crate::session::list(&sessions);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, s.id);

        let found = crate::learning::search_sessions(&sessions, "needle-alpha", 5).unwrap();
        assert!(found.contains(&s.id), "{found}");
        assert!(!found.contains("beef-1234"), "trace must not appear in session search: {found}");

        let _ = fs::remove_dir_all(&data);
    }
}
