//! Agent loop: ask the model, run the tool calls it makes (through the permission check),
//! send results back, repeat until it answers without tools or the turn limit is hit.

use llm::{ChatRequest, Message, Provider, Stop, ToolResult, ToolSpec};
use std::path::Path;

pub const SYSTEM: &str = "You are Peridot, a coding and task agent working in the user's workspace. \
Use the tools to read, search, edit and run things; prefer small, exact edits. Answer briefly when done.";

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    ToolCall { name: String, args: String },
    ToolResult { name: String, ok: bool, content: String },
    Fallback { from: String, to: String, reason: String },
    Usage { turn: usize, input: u64, output: u64, cached_input: Option<u64>, cache_write: Option<u64> },
    Verify { state: String, checks: Vec<verify::VerifyCheckResult> },
    Final(String),
}

pub mod learning;
pub mod ponytail;
pub mod prompts;
pub mod session;
pub mod skills;
pub mod trace;
pub mod verify;

/// `extra = false` leaves out ls, find and plan (`[tools] extra` in config).
pub fn tool_specs(extra: bool) -> Vec<ToolSpec> {
    tools::specs()
        .into_iter()
        .filter(|(n, _, _)| extra || !tools::EXTRA_TOOLS.contains(n))
        .map(|(n, d, p)| ToolSpec { name: n.into(), description: d.into(), parameters: p })
        .collect()
}

const MAX_DOCS: usize = 32 * 1024;
const MAX_PROFILE: usize = 4 * 1024;
const KEEP_RECENT_TOOL_RESULTS: usize = 4;
const PRUNED_TOOL_CHARS: usize = 300;
const PRUNED_TOOL_NOTICE: &str = "\n...[older tool output pruned; re-read if needed]";

pub(crate) fn truncate_utf8(mut s: String, max_bytes: usize, suffix: &str) -> String {
    if s.len() > max_bytes {
        let mut cut = max_bytes;
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str(suffix);
    }
    s.trim_end().to_string()
}

/// Read `<root>/USER.md` if present, else `<global_home>/USER.md`, capped at 4 KB.
pub fn user_profile(root: &Path, global_home: Option<&Path>) -> String {
    let local = root.join("USER.md");
    if let Ok(text) = std::fs::read_to_string(&local) {
        return truncate_utf8(text.trim_end().to_string(), MAX_PROFILE, "\n(USER.md cut at 4 KB)");
    }
    if let Some(gh) = global_home {
        let global = gh.join("USER.md");
        if let Ok(text) = std::fs::read_to_string(&global) {
            return truncate_utf8(text.trim_end().to_string(), MAX_PROFILE, "\n(USER.md cut at 4 KB)");
        }
    }
    String::new()
}

/// AGENTS.md files from the project root (`.peridot/` > `.git` > filesystem root) down to `root`,
/// outermost first, capped at 32 KB. Empty when there are none.
pub fn project_docs(root: &Path) -> String {
    project_docs_multi(&[root.to_path_buf()])
}

/// Collect `AGENTS.md` instructions across multiple attached workspace roots (deduplicated, capped at 32 KB).
pub fn project_docs_multi(roots: &[std::path::PathBuf]) -> String {
    let mut seen = std::collections::BTreeSet::new();
    let mut blocks = Vec::new();
    for root in roots {
        let mut dirs = Vec::new();
        let stop_at = root
            .ancestors()
            .find(|d| d.join(".peridot").is_dir())
            .or_else(|| root.ancestors().find(|d| d.join(".git").exists()));
        for d in root.ancestors() {
            dirs.push(d);
            if Some(d) == stop_at {
                break;
            }
        }
        for d in dirs.iter().rev() {
            let p = d.join("AGENTS.md");
            if let Ok(canon) = std::fs::canonicalize(&p) {
                if !seen.insert(canon) {
                    continue;
                }
                if let Ok(text) = std::fs::read_to_string(&p) {
                    let clean = learning::strip_invisible_unicode(text.trim_end());
                    blocks.push(format!("## {}\n{}\n\n", tools::show(&p), clean));
                }
            }
        }
    }
    truncate_utf8(blocks.concat(), MAX_DOCS, "\n(AGENTS.md text cut at 32 KB)")
}

/// System prompt: `SYSTEM`, plus project instructions, user profile, and optional skills catalog.
pub fn system_prompt(docs: &str) -> String {
    system_prompt_full(docs, "", "")
}

pub fn system_prompt_full(docs: &str, profile: &str, skills_catalog: &str) -> String {
    system_prompt_with_heart("", "", docs, profile, skills_catalog)
}

pub fn system_prompt_sections_for_context(
    ctx: &prompts::PromptContext<'_>,
    heart: &str,
    mind_snapshot: &str,
    docs: &str,
    profile: &str,
    skills_catalog: &str,
) -> prompts::AssembledPrompt {
    prompts::assemble(ctx, heart, mind_snapshot, docs, profile, skills_catalog)
}

pub fn system_prompt_sections(
    heart: &str,
    mind_snapshot: &str,
    docs: &str,
    profile: &str,
    skills_catalog: &str,
) -> Vec<(&'static str, String)> {
    let mut sections = Vec::new();
    let identity = if heart.trim().is_empty() {
        SYSTEM.to_string()
    } else {
        heart.trim().to_string()
    };
    sections.push(("identity", identity));
    sections.push(("learning_guidance", format!("\n\n{}", learning::LEARNING_GUIDANCE)));
    if !mind_snapshot.is_empty() {
        sections.push(("mind", format!("\n\n# Persistent mind (MIND.md)\n{mind_snapshot}")));
    }
    if !docs.is_empty() {
        sections.push(("agents_md", format!("\n\n# Project instructions\n{docs}")));
    }
    if !profile.is_empty() {
        sections.push(("user_profile", format!("\n\n# User profile\n{profile}")));
    }
    if !skills_catalog.is_empty() {
        sections.push((
            "skills_catalog",
            format!("\n\n# Available skills\nRead a skill's SKILL.md when its description matches the task:\n{skills_catalog}"),
        ));
    }
    sections
}

pub fn system_prompt_with_heart(
    heart: &str,
    mind_snapshot: &str,
    docs: &str,
    profile: &str,
    skills_catalog: &str,
) -> String {
    system_prompt_sections(heart, mind_snapshot, docs, profile, skills_catalog)
        .into_iter()
        .map(|(_, s)| s)
        .collect::<Vec<_>>()
        .concat()
}

pub fn tool_schema_bytes(tools: &[ToolSpec]) -> usize {
    let arr = pjson::Value::Arr(
        tools
            .iter()
            .map(|t| {
                pjson::obj([
                    ("name", t.name.as_str().into()),
                    ("description", t.description.as_str().into()),
                    ("parameters", t.parameters.clone()),
                ])
            })
            .collect(),
    );
    pjson::dumps(&arr).len()
}

pub fn context_cap_notices(
    heart: &str,
    docs: &str,
    profile: &str,
    skills: &[skills::SkillMeta],
    skills_catalog: &str,
    is_local: bool,
) -> Vec<String> {
    let mut notices = Vec::new();
    if heart.ends_with("cut at 4 KB)") || heart.len() >= learning::HEART_CHAR_LIMIT {
        notices.push("HEART.md hit 4 KB cap".into());
    }
    if docs.ends_with("cut at 32 KB)") || docs.len() >= MAX_DOCS {
        notices.push("AGENTS.md hit 32 KB cap".into());
    }
    if profile.ends_with("cut at 4 KB)") || profile.len() >= MAX_PROFILE {
        notices.push("USER.md hit 4 KB cap".into());
    }
    let want = if is_local { "local" } else { "cloud" };
    let eligible = skills
        .iter()
        .filter(|s| s.targets == "both" || s.targets == want)
        .count();
    let shown = if skills_catalog.is_empty() {
        0
    } else {
        skills_catalog.lines().count()
    };
    if eligible > shown {
        let cap = if is_local { 1500 } else { 6000 };
        notices.push(format!(
            "skills catalog hit {cap} char cap ({shown}/{eligible} skills included)"
        ));
    }
    notices
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PruneStats {
    pub total_results: usize,
    pub kept_full: usize,
    pub pruned: usize,
    pub bytes_saved: usize,
}

/// Keep only recent tool outputs full-length in active model context while
/// leaving caller/session transcripts untouched, returning pruning stats.
pub fn prune_request_for_model_with_stats(req: &ChatRequest) -> (ChatRequest, PruneStats) {
    prune_request_batched(req, 1)
}

/// How many results to prune in one step. Pruning rewrites an earlier message, which loses the
/// prompt cache from that point, so it happens in steps. Anthropic reads cached history at a
/// tenth of the price and ties thinking to it, so there it does not happen at all.
pub fn prune_batch(is_local: bool, provider_kind: &str, cache: bool) -> usize {
    match (is_local, provider_kind) {
        (true, _) => 1,
        (false, "anthropic") if cache => usize::MAX,
        _ => 8,
    }
}

/// Prune old tool outputs `batch` results at a time (0 counts as 1).
pub fn prune_request_batched(req: &ChatRequest, batch: usize) -> (ChatRequest, PruneStats) {
    let total_results: usize = req
        .messages
        .iter()
        .map(|m| match m {
            Message::ToolResults(rs) => rs.len(),
            _ => 0,
        })
        .sum();
    let batch = batch.max(1);
    let prunable = total_results.saturating_sub(KEEP_RECENT_TOOL_RESULTS) / batch * batch;
    if prunable == 0 {
        return (
            req.clone(),
            PruneStats {
                total_results,
                kept_full: total_results,
                pruned: 0,
                bytes_saved: 0,
            },
        );
    }
    let mut to_prune = prunable;
    let mut out = req.clone();
    let mut pruned = 0usize;
    let mut bytes_saved = 0usize;
    for m in &mut out.messages {
        if let Message::ToolResults(rs) = m {
            for r in rs {
                if to_prune == 0 {
                    break;
                }
                to_prune -= 1;
                if r.content.chars().count() > PRUNED_TOOL_CHARS {
                    let old_len = r.content.len();
                    let prefix: String = r.content.chars().take(PRUNED_TOOL_CHARS).collect();
                    r.content = format!("{prefix}{PRUNED_TOOL_NOTICE}");
                    pruned += 1;
                    bytes_saved += old_len.saturating_sub(r.content.len());
                }
            }
        }
    }
    let stats = PruneStats {
        total_results,
        kept_full: total_results - prunable,
        pruned,
        bytes_saved,
    };
    (out, stats)
}

/// Keep only recent tool outputs full-length in active model context while
/// leaving caller/session transcripts untouched.
pub fn prune_request_for_model(req: &ChatRequest) -> ChatRequest {
    prune_request_for_model_with_stats(req).0
}

#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub verify: Option<verify::VerifyConfig>,
    pub interactive_verify_approve: bool,
    pub trace: Option<std::rc::Rc<trace::TraceRecorder>>,
    pub trace_meta: Option<trace::TraceMeta>,
    /// Tool results pruned per step; see `prune_batch`. 0 means 1.
    pub prune_batch: usize,
}

/// Run the loop on `req` (history and new prompt already in `req.messages`).
/// `on_message` sees every message the loop adds, for session files.
pub fn run(
    provider: &dyn Provider,
    ctx: &tools::Ctx,
    req: ChatRequest,
    max_turns: usize,
    on_event: &mut dyn FnMut(&Event),
    on_message: &mut dyn FnMut(&Message),
) -> Result<String, String> {
    run_with_options(provider, ctx, req, max_turns, &RunOptions::default(), on_event, on_message)
}

/// Run the loop with optional verification gate settings.
pub fn run_with_options(
    provider: &dyn Provider,
    ctx: &tools::Ctx,
    mut req: ChatRequest,
    max_turns: usize,
    opts: &RunOptions,
    on_event: &mut dyn FnMut(&Event),
    on_message: &mut dyn FnMut(&Message),
) -> Result<String, String> {
    let max_tokens = req.max_tokens;
    let mut push = |req: &mut ChatRequest, m: Message| {
        on_message(&m);
        req.messages.push(m);
    };
    let mut mutated_this_turn = false;
    let mut needs_verify = false;
    let mut repairs_used = 0usize;
    let t_meta = opts.trace_meta.as_ref();

    for turn_idx in 0..max_turns {
        let turn_num = turn_idx + 1;
        let turn_started = std::time::Instant::now();
        let pruned = prune_request_batched(&req, opts.prune_batch).0;
        let ctx_sha = opts.trace.as_ref().map(|tr| {
            let sha = trace::compute_context_sha256(&pruned);
            tr.record_turn_start(t_meta, turn_num, &sha);
            sha
        });
        let chat_started = std::time::Instant::now();
        let resp = match provider.chat(&pruned) {
            Ok(r) => {
                let chat_ms = chat_started.elapsed().as_millis() as u64;
                if let (Some(tr), Some(sha)) = (opts.trace.as_ref(), ctx_sha.as_deref()) {
                    tr.record_model_call(t_meta, turn_num, sha, chat_ms, r.usage);
                }
                r
            }
            Err(e) => {
                let msg = e.to_string();
                let chat_ms = chat_started.elapsed().as_millis() as u64;
                if let Some(tr) = opts.trace.as_ref() {
                    tr.record_error(t_meta, Some(turn_num), ctx_sha.as_deref(), Some(chat_ms), None, &msg);
                    tr.record_turn_end(
                        t_meta,
                        turn_num,
                        turn_started.elapsed().as_millis() as u64,
                        Some("model_error"),
                    );
                }
                return Err(msg);
            }
        };
        if let Some(u) = resp.usage {
            on_event(&Event::Usage {
                turn: turn_num,
                input: u.input,
                output: u.output,
                cached_input: u.cached_input,
                cache_write: u.cache_write,
            });
        }
        let (calls, text, stop) = (resp.tool_calls.clone(), resp.text.clone(), resp.stop.clone());
        push(&mut req, resp.into_message());
        if calls.is_empty() {
            match stop {
                Stop::End => {
                    if let Some(vcfg) = opts.verify.as_ref().filter(|v| v.enabled) {
                        if mutated_this_turn || needs_verify {
                            let v_started = std::time::Instant::now();
                            let rep = verify::run_verify(ctx, vcfg, opts.interactive_verify_approve);
                            let v_ms = v_started.elapsed().as_millis() as u64;
                            if let Some(tr) = opts.trace.as_ref() {
                                let v_detail = format!("{} check(s)", rep.checks.len());
                                tr.record_verify(
                                    t_meta,
                                    turn_num,
                                    rep.state.as_str(),
                                    v_ms,
                                    Some(&v_detail),
                                );
                            }
                            on_event(&Event::Verify {
                                state: rep.state.as_str().to_string(),
                                checks: rep.checks.clone(),
                            });
                            if rep.state == verify::VerifyState::Failed {
                                if repairs_used < vcfg.repair_budget && turn_idx + 1 < max_turns {
                                    repairs_used += 1;
                                    needs_verify = true;
                                    mutated_this_turn = false;
                                    if let Some(tr) = opts.trace.as_ref() {
                                        tr.record_turn_end(
                                            t_meta,
                                            turn_num,
                                            turn_started.elapsed().as_millis() as u64,
                                            Some("verify_repair"),
                                        );
                                    }
                                    push(
                                        &mut req,
                                        Message::User(format!(
                                            "[verification failed]\n{}",
                                            verify::format_failure(&rep)
                                        )),
                                    );
                                    continue;
                                }
                                let err_msg = format!(
                                    "verification FAILED: {}",
                                    verify::format_failure(&rep)
                                );
                                if let Some(tr) = opts.trace.as_ref() {
                                    let dur = turn_started.elapsed().as_millis() as u64;
                                    tr.record_error(
                                        t_meta,
                                        Some(turn_num),
                                        None,
                                        Some(dur),
                                        Some(rep.state.as_str()),
                                        &err_msg,
                                    );
                                    tr.record_turn_end(t_meta, turn_num, dur, Some("verify_failed"));
                                }
                                return Err(err_msg);
                            }
                        }
                    }
                    if let Some(tr) = opts.trace.as_ref() {
                        tr.record_turn_end(
                            t_meta,
                            turn_num,
                            turn_started.elapsed().as_millis() as u64,
                            Some("completed"),
                        );
                    }
                    if !ctx.hooks.is_empty() {
                        let stop_notes = tools::hooks::run_stop_hooks(
                            &ctx.hooks,
                            &text,
                            &ctx.root,
                            &ctx.scratch,
                            &ctx.secret_vars,
                        );
                        if !stop_notes.is_empty() {
                            on_event(&Event::ToolResult {
                                name: "stop_hook".into(),
                                ok: true,
                                content: stop_notes.join("\n"),
                            });
                        }
                    }
                    on_event(&Event::Final(text.clone()));
                    return Ok(text);
                }
                Stop::MaxTokens => {
                    let err_msg = format!("reply cut off at max_tokens ({max_tokens}); partial text: {text}");
                    if let Some(tr) = opts.trace.as_ref() {
                        let dur = turn_started.elapsed().as_millis() as u64;
                        tr.record_error(t_meta, Some(turn_num), None, Some(dur), None, &err_msg);
                        tr.record_turn_end(t_meta, turn_num, dur, Some("max_tokens"));
                    }
                    return Err(err_msg);
                }
                Stop::ToolUse => {
                    let err_msg = "model reported tool use but sent no tool calls".to_string();
                    if let Some(tr) = opts.trace.as_ref() {
                        let dur = turn_started.elapsed().as_millis() as u64;
                        tr.record_error(t_meta, Some(turn_num), None, Some(dur), None, &err_msg);
                        tr.record_turn_end(t_meta, turn_num, dur, Some("empty_tool_use"));
                    }
                    return Err(err_msg);
                }
                Stop::Other(why) => {
                    let err_msg = format!("model stopped: {why}");
                    if let Some(tr) = opts.trace.as_ref() {
                        let dur = turn_started.elapsed().as_millis() as u64;
                        tr.record_error(t_meta, Some(turn_num), None, Some(dur), None, &err_msg);
                        tr.record_turn_end(t_meta, turn_num, dur, Some("stopped"));
                    }
                    return Err(err_msg);
                }
            }
        }
        let mut results = Vec::new();
        for c in calls {
            let args_json = pjson::dumps(&c.args);
            on_event(&Event::ToolCall { name: c.name.clone(), args: args_json.clone() });
            if let Some(tr) = opts.trace.as_ref() {
                tr.clear_decisions();
            }
            let tool_started = std::time::Instant::now();
            // Only tools the model was offered may run (config can switch some off).
            let offered = req.tools.iter().any(|t| t.name == c.name);
            let r = if offered {
                tools::hooks::run_tool_with_hooks(ctx, &ctx.hooks, &c.name, &c.args)
            } else {
                Err(format!("unknown tool '{}'", c.name))
            };
            let tool_ms = tool_started.elapsed().as_millis() as u64;
            let (ok, content) = match r {
                Ok(s) => {
                    if c.name == "write" || c.name == "edit" {
                        mutated_this_turn = true;
                    } else if c.name == "bash" {
                        let cmd = c.args.get("command").and_then(|v| v.as_str()).unwrap_or("");
                        if !tools::is_safe_readonly_command(cmd) {
                            mutated_this_turn = true;
                        }
                    }
                    (true, s)
                }
                Err(s) => (false, s),
            };
            if let Some(tr) = opts.trace.as_ref() {
                let decision = tr
                    .pop_decision_for(&c.name)
                    .map(|d| d.as_str())
                    .unwrap_or_else(|| {
                        if offered && c.name == "plan" {
                            "allow"
                        } else {
                            "unknown"
                        }
                    });
                let exit_code = if c.name == "bash" {
                    *ctx.last_bash_exit_code.borrow()
                } else {
                    None
                };
                let status_tag = if ok { "ok" } else { "err" };
                let detail = format!("args={args_json} | {status_tag}={content}");
                let err_field = if ok { None } else { Some(content.as_str()) };
                tr.record_tool_call(
                    t_meta,
                    turn_num,
                    &c.name,
                    decision,
                    tool_ms,
                    exit_code,
                    Some(&detail),
                    err_field,
                );
            }
            on_event(&Event::ToolResult { name: c.name.clone(), ok, content: content.clone() });
            results.push(ToolResult { id: c.id, name: c.name, content, is_error: !ok });
        }
        if let Some(tr) = opts.trace.as_ref() {
            tr.record_turn_end(
                t_meta,
                turn_num,
                turn_started.elapsed().as_millis() as u64,
                Some("tool_use"),
            );
        }
        push(&mut req, Message::ToolResults(results));
    }
    let err_msg = format!("no final answer after {max_turns} turns");
    if let Some(tr) = opts.trace.as_ref() {
        tr.record_error(t_meta, None, None, None, None, &err_msg);
    }
    Err(err_msg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use llm::{ChatResponse, LlmError, ToolCall};
    use std::cell::RefCell;

    /// Replays canned replies and records each request it was given.
    struct Scripted {
        replies: RefCell<Vec<ChatResponse>>,
        seen: RefCell<Vec<ChatRequest>>,
    }

    impl Provider for Scripted {
        fn name(&self) -> &str {
            "scripted"
        }
        fn chat(&self, req: &ChatRequest) -> Result<ChatResponse, LlmError> {
            self.seen.borrow_mut().push(req.clone());
            Ok(self.replies.borrow_mut().remove(0))
        }
    }

    fn workspace(name: &str) -> std::path::PathBuf {
        let d = tools::test_scratch_dir(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn req(prompt: &str, extra: bool) -> ChatRequest {
        ChatRequest {
            system: SYSTEM.into(),
            messages: vec![Message::User(prompt.into())],
            tools: tool_specs(extra),
            max_tokens: 1000,
            effort: None,
            thinking: true,
            cache: false,
        }
    }

    #[test]
    fn tools_switched_off_cannot_run() {
        let d = workspace("agent-extra-off");
        let ctx = tools::Ctx::new(&d, tools::Mode::ReadOnly, d.join(".s"), Box::new(|_| false)).unwrap();
        let p = Scripted {
            replies: RefCell::new(vec![
                ChatResponse {
                    text: String::new(),
                    tool_calls: vec![ToolCall { id: "1".into(), name: "ls".into(), args: pjson::parse("{}").unwrap() }],
                    stop: Stop::ToolUse,
                    raw: None,
                    usage: None,
                },
                ChatResponse { text: "ok".into(), tool_calls: vec![], stop: Stop::End, raw: None, usage: None },
            ]),
            seen: RefCell::new(vec![]),
        };
        run(&p, &ctx, req("x", false), 3, &mut |_| {}, &mut |_| {}).unwrap();
        let seen = p.seen.borrow();
        assert!(!seen[0].tools.iter().any(|t| t.name == "ls"));
        match seen[1].messages.last().unwrap() {
            Message::ToolResults(rs) => assert!(rs[0].is_error && rs[0].content.contains("unknown tool")),
            m => panic!("{m:?}"),
        }
    }

    #[test]
    fn agents_md_outermost_first_and_capped() {
        let d = workspace("agents-md");
        std::fs::create_dir_all(d.join(".git")).unwrap();
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::write(d.join("AGENTS.md"), "outer rule").unwrap();
        std::fs::write(d.join("sub/AGENTS.md"), "inner rule").unwrap();
        let docs = project_docs(&d.join("sub"));
        let (o, i) = (docs.find("outer rule").unwrap(), docs.find("inner rule").unwrap());
        assert!(o < i, "{docs}");
        assert!(system_prompt(&docs).contains("# Project instructions"));
        assert!(system_prompt("").starts_with(SYSTEM));
        std::fs::write(d.join("AGENTS.md"), "é".repeat(40_000)).unwrap();
        let big = project_docs(&d);
        assert!(big.len() < 33 * 1024 && big.ends_with("cut at 32 KB)"));
    }

    #[test]
    fn tool_call_then_final_answer() {
        let d = workspace("agent-loop");
        std::fs::write(d.join("a.txt"), "peridot").unwrap();
        let ctx = tools::Ctx::new(&d, tools::Mode::ReadOnly, d.join(".s"), Box::new(|_| false)).unwrap();
        let p = Scripted {
            replies: RefCell::new(vec![
                ChatResponse {
                    text: String::new(),
                    tool_calls: vec![
                        ToolCall { id: "1".into(), name: "read".into(), args: pjson::parse(r#"{"path":"a.txt"}"#).unwrap() },
                        ToolCall { id: "2".into(), name: "write".into(), args: pjson::parse(r#"{"path":"b.txt","content":"x"}"#).unwrap() },
                    ],
                    stop: Stop::ToolUse,
                    raw: None,
                    usage: None,
                },
                ChatResponse { text: "It says peridot.".into(), tool_calls: vec![], stop: Stop::End, raw: None, usage: None },
            ]),
            seen: RefCell::new(vec![]),
        };
        let mut events = Vec::new();
        let mut saved = Vec::new();
        let out = run(&p, &ctx, req("what is in a.txt?", true), 5, &mut |e| events.push(e.clone()), &mut |m| saved.push(m.clone())).unwrap();
        assert_eq!(out, "It says peridot.");
        assert!(!d.join("b.txt").exists(), "read-only mode must deny write");
        let second = &p.seen.borrow()[1];
        match second.messages.last().unwrap() {
            Message::ToolResults(rs) => {
                assert_eq!(rs[0].content, "1\tperidot");
                assert!(!rs[0].is_error);
                assert!(rs[1].is_error && rs[1].content.starts_with("denied"));
            }
            m => panic!("expected tool results, got {m:?}"),
        }
        assert_eq!(events.len(), 5); // 2 calls + 2 results + final
        assert_eq!(saved.len(), 3); // assistant, tool results, final assistant
    }

    #[test]
    fn turn_limit_is_an_error() {
        let d = workspace("agent-limit");
        let ctx = tools::Ctx::new(&d, tools::Mode::ReadOnly, d.join(".s"), Box::new(|_| false)).unwrap();
        let call = ChatResponse {
            text: String::new(),
            tool_calls: vec![ToolCall { id: "1".into(), name: "grep".into(), args: pjson::parse(r#"{"pattern":"x"}"#).unwrap() }],
            stop: Stop::ToolUse,
            raw: None,
            usage: None,
        };
        let p = Scripted { replies: RefCell::new(vec![call.clone(), call]), seen: RefCell::new(vec![]) };
        assert_eq!(run(&p, &ctx, req("loop", true), 2, &mut |_| {}, &mut |_| {}).unwrap_err(), "no final answer after 2 turns");
    }

    #[test]
    fn user_profile_prefers_workspace_then_global_and_caps_at_4kb() {
        let d = workspace("user-profile");
        let global = d.join("global");
        let ws = d.join("ws");
        std::fs::create_dir_all(&global).unwrap();
        std::fs::create_dir_all(&ws).unwrap();
        std::fs::write(global.join("USER.md"), "global pref").unwrap();
        assert_eq!(user_profile(&ws, Some(&global)), "global pref");

        std::fs::write(ws.join("USER.md"), "ws pref").unwrap();
        assert_eq!(user_profile(&ws, Some(&global)), "ws pref");
        assert!(system_prompt_full("", "ws pref", "").contains("# User profile\nws pref"));

        std::fs::write(ws.join("USER.md"), "a".repeat(6000)).unwrap();
        let capped = user_profile(&ws, Some(&global));
        assert!(capped.len() < 4200 && capped.ends_with("cut at 4 KB)"));
    }

    #[test]
    fn older_tool_outputs_are_pruned_for_model_but_kept_in_session() {
        let mut r = req("go", false);
        for i in 0..6 {
            r.messages.push(Message::ToolResults(vec![ToolResult {
                id: format!("c{i}"),
                name: "read".into(),
                content: format!("{i}:").repeat(250),
                is_error: false,
            }]));
        }
        let orig_first_len = match &r.messages[1] {
            Message::ToolResults(rs) => rs[0].content.len(),
            _ => unreachable!(),
        };
        let (pruned, stats) = prune_request_for_model_with_stats(&r);
        assert_eq!(
            stats,
            PruneStats {
                total_results: 6,
                kept_full: 4,
                pruned: 2,
                bytes_saved: stats.bytes_saved,
            }
        );
        assert!(stats.bytes_saved > 0);
        for idx in 1..=2 {
            match &pruned.messages[idx] {
                Message::ToolResults(rs) => assert!(rs[0].content.ends_with(PRUNED_TOOL_NOTICE)),
                _ => unreachable!(),
            }
        }
        for idx in 3..=6 {
            match &pruned.messages[idx] {
                Message::ToolResults(rs) => assert!(!rs[0].content.contains("older tool output pruned")),
                _ => unreachable!(),
            }
        }
        // Caller's full transcript remains intact.
        match &r.messages[1] {
            Message::ToolResults(rs) => assert_eq!(rs[0].content.len(), orig_first_len),
            _ => unreachable!(),
        }
    }

    #[test]
    fn pruning_in_steps_keeps_earlier_messages_unchanged_between_steps() {
        let with = |n: usize| {
            let mut r = req("go", false);
            for i in 0..n {
                r.messages.push(Message::ToolResults(vec![ToolResult {
                    id: format!("c{i}"),
                    name: "read".into(),
                    content: format!("{i:02}:").repeat(200),
                    is_error: false,
                }]));
            }
            r
        };
        let pruned = |n: usize, batch| prune_request_batched(&with(n), batch);
        for n in 0..12 {
            assert_eq!(pruned(n, 8).1.pruned, 0, "{n} results");
        }
        let step = pruned(12, 8).0.messages;
        for n in 12..20 {
            let (req, stats) = pruned(n, 8);
            assert_eq!((stats.pruned, stats.kept_full), (8, n - 8));
            assert_eq!(req.messages[..step.len()], step[..], "{n} results");
        }
        assert_eq!(pruned(20, 8).1.pruned, 16);
        assert_eq!(pruned(200, usize::MAX).1.pruned, 0);
        assert_eq!((prune_batch(true, "anthropic", true), prune_batch(false, "anthropic", true)), (1, usize::MAX));
        assert_eq!((prune_batch(false, "anthropic", false), prune_batch(false, "openai", true)), (8, 8));
    }

    #[test]
    fn emits_per_turn_usage_events() {
        let d = workspace("agent-usage");
        std::fs::write(d.join("a.txt"), "hi").unwrap();
        let ctx = tools::Ctx::new(&d, tools::Mode::ReadOnly, d.join(".s"), Box::new(|_| false)).unwrap();
        let p = Scripted {
            replies: RefCell::new(vec![
                ChatResponse {
                    text: String::new(),
                    tool_calls: vec![ToolCall { id: "1".into(), name: "read".into(), args: pjson::parse(r#"{"path":"a.txt"}"#).unwrap() }],
                    stop: Stop::ToolUse,
                    raw: None,
                    usage: Some(llm::Usage { input: 100, output: 12, cached_input: Some(40), cache_write: None }),
                },
                ChatResponse {
                    text: "done".into(),
                    tool_calls: vec![],
                    stop: Stop::End,
                    raw: None,
                    usage: Some(llm::Usage { input: 240, output: 18, cached_input: None, cache_write: None }),
                },
            ]),
            seen: RefCell::new(vec![]),
        };
        let mut events = Vec::new();
        let out = run(&p, &ctx, req("read", true), 4, &mut |e| events.push(e.clone()), &mut |_| {}).unwrap();
        assert_eq!(out, "done");
        assert_eq!(
            events[0],
            Event::Usage { turn: 1, input: 100, output: 12, cached_input: Some(40), cache_write: None }
        );
        assert_eq!(
            events[3],
            Event::Usage { turn: 2, input: 240, output: 18, cached_input: None, cache_write: None }
        );
    }

    fn verify_marker_cmd() -> String {
        #[cfg(windows)]
        {
            r#"findstr /C:"PASS" status.txt >NUL"#.into()
        }
        #[cfg(not(windows))]
        {
            "grep -q PASS status.txt".into()
        }
    }

    #[test]
    fn verify_gate_repairs_failure_and_completes_verified() {
        let d = workspace("verify-gate-repair");
        std::fs::write(d.join("status.txt"), "FAIL\n").unwrap();
        let ctx = tools::Ctx::new(&d, tools::Mode::WorkspaceWrite, d.join(".s"), Box::new(|_| false)).unwrap();
        let p = Scripted {
            replies: RefCell::new(vec![
                ChatResponse {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "edit".into(),
                        args: pjson::parse(r#"{"path":"status.txt","old_text":"FAIL","new_text":"STILL_BAD"}"#).unwrap(),
                    }],
                    stop: Stop::ToolUse,
                    raw: None,
                    usage: None,
                },
                ChatResponse { text: "first done".into(), tool_calls: vec![], stop: Stop::End, raw: None, usage: None },
                ChatResponse {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "2".into(),
                        name: "edit".into(),
                        args: pjson::parse(r#"{"path":"status.txt","old_text":"STILL_BAD","new_text":"PASS"}"#).unwrap(),
                    }],
                    stop: Stop::ToolUse,
                    raw: None,
                    usage: None,
                },
                ChatResponse { text: "fixed and verified".into(), tool_calls: vec![], stop: Stop::End, raw: None, usage: None },
            ]),
            seen: RefCell::new(vec![]),
        };
        let opts = RunOptions {
            verify: Some(verify::VerifyConfig {
                enabled: true,
                repair_budget: 2,
                commands: vec![verify_marker_cmd()],
                allow_auto: false,
                timeout_s: 30,
            }),
            interactive_verify_approve: false,
            ..Default::default()
        };
        let mut events = Vec::new();
        let mut msgs = Vec::new();
        let out = run_with_options(&p, &ctx, req("fix status", false), 6, &opts, &mut |e| events.push(e.clone()), &mut |m| msgs.push(m.clone())).unwrap();
        assert_eq!(out, "fixed and verified");
        let verify_states: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::Verify { state, .. } => Some(state.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(verify_states, vec!["FAILED", "VERIFIED"]);
        assert!(msgs.iter().any(|m| matches!(m, Message::User(t) if t.starts_with("[verification failed]"))));
    }

    #[test]
    fn verify_gate_budget_zero_fails_and_is_never_masked() {
        let d = workspace("verify-gate-budget0");
        std::fs::write(d.join("status.txt"), "FAIL\n").unwrap();
        let ctx = tools::Ctx::new(&d, tools::Mode::WorkspaceWrite, d.join(".s"), Box::new(|_| false)).unwrap();
        let p = Scripted {
            replies: RefCell::new(vec![
                ChatResponse {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "write".into(),
                        args: pjson::parse(r#"{"path":"status.txt","content":"BAD\n"}"#).unwrap(),
                    }],
                    stop: Stop::ToolUse,
                    raw: None,
                    usage: None,
                },
                ChatResponse { text: "done".into(), tool_calls: vec![], stop: Stop::End, raw: None, usage: None },
            ]),
            seen: RefCell::new(vec![]),
        };
        let opts = RunOptions {
            verify: Some(verify::VerifyConfig {
                enabled: true,
                repair_budget: 0,
                commands: vec![verify_marker_cmd()],
                allow_auto: false,
                timeout_s: 30,
            }),
            interactive_verify_approve: false,
            ..Default::default()
        };
        let mut events = Vec::new();
        let err = run_with_options(&p, &ctx, req("write bad", false), 4, &opts, &mut |e| events.push(e.clone()), &mut |_| {}).unwrap_err();
        assert!(err.starts_with("verification FAILED:"), "{err}");
        assert!(events.iter().any(|e| matches!(e, Event::Verify { state, .. } if state == "FAILED")));
        assert!(!events.iter().any(|e| matches!(e, Event::Final(_))));
    }

    #[test]
    fn verify_gate_stays_failed_if_model_stops_without_editing_after_repair_prompt() {
        let d = workspace("verify-gate-noedit-stop");
        std::fs::write(d.join("status.txt"), "FAIL\n").unwrap();
        let ctx = tools::Ctx::new(&d, tools::Mode::WorkspaceWrite, d.join(".s"), Box::new(|_| false)).unwrap();
        let p = Scripted {
            replies: RefCell::new(vec![
                ChatResponse {
                    text: String::new(),
                    tool_calls: vec![ToolCall {
                        id: "1".into(),
                        name: "write".into(),
                        args: pjson::parse(r#"{"path":"status.txt","content":"STILL_FAIL\n"}"#).unwrap(),
                    }],
                    stop: Stop::ToolUse,
                    raw: None,
                    usage: None,
                },
                ChatResponse { text: "attempt 1".into(), tool_calls: vec![], stop: Stop::End, raw: None, usage: None },
                // Model stops again immediately without any tool calls/edits after repair prompt.
                ChatResponse { text: "attempt 2 without edits".into(), tool_calls: vec![], stop: Stop::End, raw: None, usage: None },
            ]),
            seen: RefCell::new(vec![]),
        };
        let opts = RunOptions {
            verify: Some(verify::VerifyConfig {
                enabled: true,
                repair_budget: 1,
                commands: vec![verify_marker_cmd()],
                allow_auto: false,
                timeout_s: 30,
            }),
            interactive_verify_approve: false,
            ..Default::default()
        };
        let mut events = Vec::new();
        let err = run_with_options(&p, &ctx, req("fix it", false), 5, &opts, &mut |e| events.push(e.clone()), &mut |_| {}).unwrap_err();
        assert!(err.starts_with("verification FAILED:"), "{err}");
        let verify_states: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::Verify { state, .. } => Some(state.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(verify_states, vec!["FAILED", "FAILED"]);
        assert!(!events.iter().any(|e| matches!(e, Event::Final(_))));
    }

    #[test]
    fn system_prompt_sections_match_full_prompt_bytes_and_fire_cap_notices() {
        let sections = system_prompt_sections(
            "Custom heart",
            "mind line",
            "project rules",
            "user pref",
            "- skill: desc",
        );
        let full = system_prompt_with_heart(
            "Custom heart",
            "mind line",
            "project rules",
            "user pref",
            "- skill: desc",
        );
        let sum_bytes: usize = sections.iter().map(|(_, s)| s.len()).sum();
        assert_eq!(sum_bytes, full.len());
        assert_eq!(
            sections.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
            vec![
                "identity",
                "learning_guidance",
                "mind",
                "agents_md",
                "user_profile",
                "skills_catalog",
            ]
        );

        let d = workspace("ctx-agents-cap");
        std::fs::write(d.join("AGENTS.md"), "a".repeat(36 * 1024)).unwrap();
        let big_docs = project_docs(&d);
        let notices = context_cap_notices("ok", &big_docs, "", &[], "", true);
        assert!(notices.iter().any(|n| n.contains("AGENTS.md hit 32 KB cap")), "{notices:?}");
    }

    #[test]
    fn flight_recorder_captures_decisions_exit_code_hash_usage_and_redacts_secrets() {
        let d = workspace("agent-flight-recorder");
        let data_dir = d.join(".data");
        let traces_dir = trace::traces_dir(&data_dir);
        let sessions_dir = data_dir.join("sessions");

        let secret_env_name = "PERIDOT_TEST_AGENT_TRACE_KEY";
        let secret_env_val = "custom-proxy-secret-value-42";
        std::env::set_var(secret_env_name, secret_env_val);

        let planted = concat!(
            "sk-ant-api03-secret123456 ",
            "nvapi-secret123456 ",
            "AIzaSySecretKey123456 ",
            "ghp_secretToken123456 ",
            "Bearer my-bearer-secret-99 ",
            "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAK\n-----END RSA PRIVATE KEY----- ",
            "custom-proxy-secret-value-42"
        );
        std::fs::write(d.join("secrets.txt"), planted).unwrap();
        std::fs::write(d.join("outside.txt"), "nope").unwrap();

        let mut ctx = tools::Ctx::new(
            &d,
            tools::Mode::WorkspaceWrite,
            d.join(".s"),
            Box::new(|what| what.contains("echo trace_yes")),
        )
        .unwrap();
        ctx.secret_vars.push(secret_env_name.to_string());

        let meta = trace::TraceMeta {
            provider: "scripted".into(),
            model: "test-model-1".into(),
            effort: Some("medium".into()),
            parent_run_id: None,
        };
        let rec = std::rc::Rc::new(
            trace::TraceRecorder::new(
                &traces_dir,
                "cafe-0001",
                meta.clone(),
                true,
                ctx.secret_vars.clone(),
            )
            .unwrap(),
        );
        let hook_rec = std::rc::Rc::clone(&rec);
        ctx.decision_hook = Some(Box::new(move |tool, _what, outcome| {
            hook_rec.push_decision(tool, outcome);
        }));

        #[cfg(windows)]
        let bash_ok_cmd = "echo trace_yes & exit /b 3";
        #[cfg(not(windows))]
        let bash_ok_cmd = "echo trace_yes; exit 3";

        let p = Scripted {
            replies: RefCell::new(vec![
                ChatResponse {
                    text: String::new(),
                    tool_calls: vec![
                        ToolCall {
                            id: "1".into(),
                            name: "read".into(),
                            args: pjson::parse(r#"{"path":"secrets.txt"}"#).unwrap(),
                        },
                        ToolCall {
                            id: "2".into(),
                            name: "write".into(),
                            args: pjson::parse(r#"{"path":"out.txt","content":"ok"}"#).unwrap(),
                        },
                        ToolCall {
                            id: "3".into(),
                            name: "bash".into(),
                            args: pjson::parse(&format!(r#"{{"command":"{bash_ok_cmd}"}}"#)).unwrap(),
                        },
                        ToolCall {
                            id: "4".into(),
                            name: "bash".into(),
                            args: pjson::parse(r#"{"command":"echo denied_ask"}"#).unwrap(),
                        },
                        ToolCall {
                            id: "5".into(),
                            name: "write".into(),
                            args: pjson::parse(r#"{"path":"../escape.txt","content":"no"}"#).unwrap(),
                        },
                    ],
                    stop: Stop::ToolUse,
                    raw: None,
                    usage: Some(llm::Usage {
                        input: 150,
                        output: 40,
                        cached_input: Some(25),
                        cache_write: None,
                    }),
                },
                ChatResponse {
                    text: "all done".into(),
                    tool_calls: vec![],
                    stop: Stop::End,
                    raw: None,
                    usage: Some(llm::Usage {
                        input: 320,
                        output: 10,
                        cached_input: None,
                        cache_write: None,
                    }),
                },
            ]),
            seen: RefCell::new(vec![]),
        };

        let opts = RunOptions {
            verify: None,
            interactive_verify_approve: false,
            trace: Some(std::rc::Rc::clone(&rec)),
            trace_meta: Some(meta.clone()),
            prune_batch: 0,
        };
        let out = run_with_options(&p, &ctx, req("run trace", true), 4, &opts, &mut |_| {}, &mut |_| {}).unwrap();
        assert_eq!(out, "all done");

        let trace_file = traces_dir.join("cafe-0001.trace.jsonl");
        assert!(trace_file.is_file());
        let saved_raw = std::fs::read_to_string(&trace_file).unwrap();
        for leaked in [
            "sk-ant-api03-secret123456",
            "nvapi-secret123456",
            "AIzaSySecretKey123456",
            "ghp_secretToken123456",
            "my-bearer-secret-99",
            "MIIEowIBAAK",
            secret_env_val,
        ] {
            assert!(!saved_raw.contains(leaked), "saved trace leaked {leaked}:\n{saved_raw}");
        }
        assert!(saved_raw.contains("[REDACTED_PEM]"), "{saved_raw}");
        assert!(saved_raw.contains("Bearer ***"), "{saved_raw}");

        let entries = trace::read_trace_lines(&traces_dir, "cafe-0001").unwrap();
        let tool_entries: Vec<&pjson::Value> = entries
            .iter()
            .filter(|e| e.get("kind").and_then(|v| v.as_str()) == Some("tool_call"))
            .collect();
        assert_eq!(tool_entries.len(), 5);
        assert_eq!(
            tool_entries
                .iter()
                .map(|e| (
                    e.get("tool").and_then(|v| v.as_str()).unwrap(),
                    e.get("decision").and_then(|v| v.as_str()).unwrap(),
                    e.get("exit_code").and_then(|v| v.as_int()),
                ))
                .collect::<Vec<_>>(),
            vec![
                ("read", "allow", None),
                ("write", "allow", None),
                ("bash", "ask_yes", Some(3)),
                ("bash", "ask_no", None),
                ("write", "deny", None),
            ]
        );

        let turn_starts: Vec<&pjson::Value> = entries
            .iter()
            .filter(|e| e.get("kind").and_then(|v| v.as_str()) == Some("turn_start"))
            .collect();
        assert_eq!(turn_starts.len(), 2);
        let expected_sha = trace::compute_context_sha256(&p.seen.borrow()[0]);
        assert_eq!(
            turn_starts[0].get("context_sha256").and_then(|v| v.as_str()),
            Some(expected_sha.as_str())
        );

        let model_calls: Vec<&pjson::Value> = entries
            .iter()
            .filter(|e| e.get("kind").and_then(|v| v.as_str()) == Some("model_call"))
            .collect();
        assert_eq!(model_calls.len(), 2);
        assert_eq!(
            model_calls[0]
                .get("usage")
                .and_then(|u| u.get("input"))
                .and_then(|v| v.as_int()),
            Some(150)
        );
        assert_eq!(
            model_calls[0]
                .get("usage")
                .and_then(|u| u.get("cached_input"))
                .and_then(|v| v.as_int()),
            Some(25)
        );

        // Also verify redact=false writes raw, and export_trace_jsonl still scrubs all secrets.
        let rec_unredacted = trace::TraceRecorder::new(
            &traces_dir,
            "cafe-0002",
            meta,
            false,
            ctx.secret_vars.clone(),
        )
        .unwrap();
        rec_unredacted.record_tool_call(None, 1, "read", "allow", 1, None, Some(planted), None);
        let unredacted_entries = trace::read_trace_lines(&traces_dir, "cafe-0002").unwrap();
        let exported = trace::export_trace_jsonl(&unredacted_entries, &ctx.secret_vars);
        std::env::remove_var(secret_env_name);
        for leaked in [
            "sk-ant-api03-secret123456",
            "nvapi-secret123456",
            "AIzaSySecretKey123456",
            "ghp_secretToken123456",
            "my-bearer-secret-99",
            "MIIEowIBAAK",
            secret_env_val,
        ] {
            assert!(!exported.contains(leaked), "export leaked {leaked}:\n{exported}");
        }

        // Verify sibling traces/ directory never pollutes session::list or learning::search_sessions.
        let _ = std::fs::create_dir_all(&sessions_dir);
        assert!(session::list(&sessions_dir).is_empty());
        let search_out = learning::search_sessions(&sessions_dir, "trace_yes", 5).unwrap();
        assert!(
            search_out.contains("no matching sessions") && !search_out.contains("cafe-0001"),
            "{search_out}"
        );
    }
}
