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
    Usage { turn: usize, input: u64, output: u64, cached_input: Option<u64> },
    Final(String),
}

pub mod learning;
pub mod session;
pub mod skills;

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

pub fn system_prompt_with_heart(
    heart: &str,
    mind_snapshot: &str,
    docs: &str,
    profile: &str,
    skills_catalog: &str,
) -> String {
    let mut out = if heart.trim().is_empty() {
        SYSTEM.to_string()
    } else {
        heart.trim().to_string()
    };
    out.push_str("\n\n");
    out.push_str(learning::LEARNING_GUIDANCE);
    if !mind_snapshot.is_empty() {
        out.push_str("\n\n# Persistent mind (MIND.md)\n");
        out.push_str(mind_snapshot);
    }
    if !docs.is_empty() {
        out.push_str("\n\n# Project instructions\n");
        out.push_str(docs);
    }
    if !profile.is_empty() {
        out.push_str("\n\n# User profile\n");
        out.push_str(profile);
    }
    if !skills_catalog.is_empty() {
        out.push_str("\n\n# Available skills\nRead a skill's SKILL.md when its description matches the task:\n");
        out.push_str(skills_catalog);
    }
    out
}

/// Keep only recent tool outputs full-length in active model context while
/// leaving caller/session transcripts untouched.
fn prune_request_for_model(req: &ChatRequest) -> ChatRequest {
    let total: usize = req
        .messages
        .iter()
        .map(|m| match m {
            Message::ToolResults(rs) => rs.len(),
            _ => 0,
        })
        .sum();
    if total <= KEEP_RECENT_TOOL_RESULTS {
        return req.clone();
    }
    let mut to_prune = total - KEEP_RECENT_TOOL_RESULTS;
    let mut out = req.clone();
    for m in &mut out.messages {
        if let Message::ToolResults(rs) = m {
            for r in rs {
                if to_prune == 0 {
                    break;
                }
                to_prune -= 1;
                if r.content.chars().count() > PRUNED_TOOL_CHARS {
                    let prefix: String = r.content.chars().take(PRUNED_TOOL_CHARS).collect();
                    r.content = format!("{prefix}{PRUNED_TOOL_NOTICE}");
                }
            }
        }
    }
    out
}

/// Run the loop on `req` (history and new prompt already in `req.messages`).
/// `on_message` sees every message the loop adds, for session files.
pub fn run(
    provider: &dyn Provider,
    ctx: &tools::Ctx,
    mut req: ChatRequest,
    max_turns: usize,
    on_event: &mut dyn FnMut(&Event),
    on_message: &mut dyn FnMut(&Message),
) -> Result<String, String> {
    let max_tokens = req.max_tokens;
    let mut push = |req: &mut ChatRequest, m: Message| {
        on_message(&m);
        req.messages.push(m);
    };
    for turn_idx in 0..max_turns {
        let pruned = prune_request_for_model(&req);
        let resp = provider.chat(&pruned).map_err(|e| e.to_string())?;
        if let Some(u) = resp.usage {
            on_event(&Event::Usage {
                turn: turn_idx + 1,
                input: u.input,
                output: u.output,
                cached_input: u.cached_input,
            });
        }
        let (calls, text, stop) = (resp.tool_calls.clone(), resp.text.clone(), resp.stop.clone());
        push(&mut req, resp.into_message());
        if calls.is_empty() {
            return match stop {
                Stop::End => {
                    on_event(&Event::Final(text.clone()));
                    Ok(text)
                }
                Stop::MaxTokens => Err(format!("reply cut off at max_tokens ({max_tokens}); partial text: {text}")),
                Stop::ToolUse => Err("model reported tool use but sent no tool calls".into()),
                Stop::Other(why) => Err(format!("model stopped: {why}")),
            };
        }
        let mut results = Vec::new();
        for c in calls {
            on_event(&Event::ToolCall { name: c.name.clone(), args: pjson::dumps(&c.args) });
            // Only tools the model was offered may run (config can switch some off).
            let r = if req.tools.iter().any(|t| t.name == c.name) {
                tools::run(ctx, &c.name, &c.args)
            } else {
                Err(format!("unknown tool '{}'", c.name))
            };
            let (ok, content) = match r {
                Ok(s) => (true, s),
                Err(s) => (false, s),
            };
            on_event(&Event::ToolResult { name: c.name.clone(), ok, content: content.clone() });
            results.push(ToolResult { id: c.id, name: c.name, content, is_error: !ok });
        }
        push(&mut req, Message::ToolResults(results));
    }
    Err(format!("no final answer after {max_turns} turns"))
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
        let pruned = prune_request_for_model(&r);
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
                    usage: Some(llm::Usage { input: 100, output: 12, cached_input: Some(40) }),
                },
                ChatResponse {
                    text: "done".into(),
                    tool_calls: vec![],
                    stop: Stop::End,
                    raw: None,
                    usage: Some(llm::Usage { input: 240, output: 18, cached_input: None }),
                },
            ]),
            seen: RefCell::new(vec![]),
        };
        let mut events = Vec::new();
        let out = run(&p, &ctx, req("read", true), 4, &mut |e| events.push(e.clone()), &mut |_| {}).unwrap();
        assert_eq!(out, "done");
        assert_eq!(
            events[0],
            Event::Usage { turn: 1, input: 100, output: 12, cached_input: Some(40) }
        );
        assert_eq!(
            events[3],
            Event::Usage { turn: 2, input: 240, output: 18, cached_input: None }
        );
    }
}
