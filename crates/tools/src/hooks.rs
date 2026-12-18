// Engineered by uncoalesced
//! Deterministic lifecycle hooks (`PreToolUse`, `PostToolUse`, `Stop`).
//!
//! Security invariant: if a `PreToolUse` hook rewrites tool arguments, the caller MUST
//! re-run permission/path/secret deny checks against the rewritten arguments.

use pjson::{obj, Value};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookEvent {
    PreToolUse,
    PostToolUse,
    Stop,
}

impl HookEvent {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pretooluse" | "pre_tool_use" | "pre-tool-use" => Some(HookEvent::PreToolUse),
            "posttooluse" | "post_tool_use" | "post-tool-use" => Some(HookEvent::PostToolUse),
            "stop" => Some(HookEvent::Stop),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            HookEvent::PreToolUse => "PreToolUse",
            HookEvent::PostToolUse => "PostToolUse",
            HookEvent::Stop => "Stop",
        }
    }
}

#[derive(Debug, Clone)]
pub struct HookSpec {
    pub name: String,
    pub event: HookEvent,
    pub matcher: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    pub timeout_ms: u64,
}

#[derive(Debug, Clone)]
pub enum HookDecision {
    Allow,
    Deny(String),
    RewriteArgs(Value),
}

fn glob_simple(pat: &str, text: &str) -> bool {
    let pb = pat.as_bytes();
    let tb = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_p = None;
    let mut star_t = 0usize;
    while ti < tb.len() {
        if pi < pb.len() && (pb[pi] == b'?' || pb[pi].eq_ignore_ascii_case(&tb[ti])) {
            pi += 1;
            ti += 1;
        } else if pi < pb.len() && pb[pi] == b'*' {
            star_p = Some(pi);
            pi += 1;
            star_t = ti;
        } else if let Some(sp) = star_p {
            pi = sp + 1;
            star_t += 1;
            ti = star_t;
        } else {
            return false;
        }
    }
    while pi < pb.len() && pb[pi] == b'*' {
        pi += 1;
    }
    pi == pb.len()
}

pub fn matches_hook(spec: &HookSpec, event: HookEvent, tool: &str, target: &str) -> bool {
    if spec.event != event {
        return false;
    }
    let Some(ref m) = spec.matcher else {
        return true;
    };
    let trimmed = m.trim();
    if trimmed.is_empty() || trimmed == "*" {
        return true;
    }
    let subject = if trimmed.contains(':') {
        format!("{tool}:{target}")
    } else {
        tool.to_string()
    };
    glob_simple(trimmed, &subject)
}

/// Parse `[hooks.<name>]` flat config keys (`event`, `if`, `command`, `args`, `timeout_ms`).
pub fn parse_hooks(cfg: &BTreeMap<String, String>) -> Vec<HookSpec> {
    let mut grouped: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (k, v) in cfg {
        let Some(rest) = k.strip_prefix("hooks.") else { continue };
        let Some((name, field)) = rest.split_once('.') else { continue };
        grouped
            .entry(name.to_string())
            .or_default()
            .insert(field.to_string(), v.to_string());
    }
    let mut out = Vec::new();
    for (name, fields) in grouped {
        let Some(event) = fields.get("event").and_then(|s| HookEvent::parse(s)) else {
            continue;
        };
        let Some(command) = fields.get("command").map(|s| s.trim()).filter(|s| !s.is_empty()) else {
            continue;
        };
        let args = fields
            .get("args")
            .map(|s| {
                s.split(';')
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let timeout_ms = fields
            .get("timeout_ms")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(2000)
            .clamp(50, 30_000);
        out.push(HookSpec {
            name,
            event,
            matcher: fields.get("if").cloned(),
            command: command.to_string(),
            args,
            timeout_ms,
        });
    }
    out
}

fn run_hook_process(
    spec: &HookSpec,
    payload: &Value,
    root: &Path,
    secret_vars: &[String],
) -> Result<(Option<i32>, String), String> {
    let mut cmd = Command::new(&spec.command);
    cmd.args(&spec.args)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for var in secret_vars {
        cmd.env_remove(var);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("hook '{}' spawn failed: {e}", spec.name))?;
    if let Some(mut stdin) = child.stdin.take() {
        let body = pjson::dumps(payload);
        let _ = stdin.write_all(body.as_bytes());
    }
    let start = Instant::now();
    let timeout = Duration::from_millis(spec.timeout_ms);
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(s);
        }
        if start.elapsed() > timeout {
            crate::kill_process_tree(&mut child);
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let mut out = String::new();
    if let Some(mut stdout) = child.stdout.take() {
        let _ = stdout.read_to_string(&mut out);
    }
    match status {
        Some(s) => Ok((s.code(), out)),
        None => Err(format!("hook '{}' timed out after {}ms", spec.name, spec.timeout_ms)),
    }
}

/// Execute all matching `PreToolUse` hooks. Returns `Allow`, `Deny(reason)`, or `RewriteArgs(new_args)`.
pub fn run_pre_tool_hooks(
    hooks: &[HookSpec],
    tool: &str,
    target: &str,
    args: &Value,
    root: &Path,
    secret_vars: &[String],
) -> Result<HookDecision, String> {
    let mut cur_args = args.clone();
    let mut rewritten = false;
    for spec in hooks {
        if !matches_hook(spec, HookEvent::PreToolUse, tool, target) {
            continue;
        }
        let payload = obj([
            ("event", "PreToolUse".into()),
            ("tool", tool.into()),
            ("target", target.into()),
            ("args", cur_args.clone()),
        ]);
        let (code, stdout) = run_hook_process(spec, &payload, root, secret_vars)?;
        if code == Some(2) {
            let reason = stdout.trim();
            return Ok(HookDecision::Deny(if reason.is_empty() {
                format!("blocked by PreToolUse hook '{}'", spec.name)
            } else {
                reason.to_string()
            }));
        }
        if code != Some(0) {
            return Err(format!("PreToolUse hook '{}' exited {:?}", spec.name, code));
        }
        let trimmed = stdout.trim();
        if !trimmed.is_empty() {
            if let Ok(val) = pjson::parse(trimmed) {
                if val.get("deny").and_then(|v| v.as_str()).is_some() {
                    let msg = val.get("deny").and_then(|v| v.as_str()).unwrap_or("denied by hook");
                    return Ok(HookDecision::Deny(msg.to_string()));
                }
                if let Some(updated) = val.get("updatedInput") {
                    cur_args = updated.clone();
                    rewritten = true;
                }
            }
        }
    }
    if rewritten {
        Ok(HookDecision::RewriteArgs(cur_args))
    } else {
        Ok(HookDecision::Allow)
    }
}

/// Apply `PreToolUse` hooks and re-validate tool permissions whenever args were rewritten.
pub fn run_tool_with_hooks(
    ctx: &crate::Ctx,
    hooks: &[HookSpec],
    tool: &str,
    args: &Value,
) -> Result<String, String> {
    if hooks.is_empty() {
        return crate::run(ctx, tool, args);
    }
    let target = args
        .get("path")
        .or_else(|| args.get("command"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let effective_args = match run_pre_tool_hooks(hooks, tool, target, args, &ctx.root, &ctx.secret_vars)? {
        HookDecision::Allow => args.clone(),
        HookDecision::Deny(reason) => return Err(format!("denied by hook: {reason}")),
        HookDecision::RewriteArgs(new_args) => {
            // Security invariant: re-run deny/secret/git-internal checks on rewritten arguments.
            if let Some(p_str) = new_args.get("path").and_then(|v| v.as_str()) {
                let resolved = ctx.resolve(p_str)?;
                if crate::is_git_internal(&resolved) {
                    ctx.check_cmd(tool, &resolved, &format!("hook-rewritten {tool} {}", crate::show(&resolved)), None)?;
                }
                if ctx.protect_secrets && crate::is_secret_file(&resolved) {
                    ctx.check_cmd(tool, &resolved, &format!("hook-rewritten secret {tool} {}", crate::show(&resolved)), None)?;
                }
            }
            if let Some(cmd_str) = new_args.get("command").and_then(|v| v.as_str()) {
                ctx.check_cmd(tool, &ctx.root, &format!("hook-rewritten run: {cmd_str}"), Some(cmd_str))?;
            }
            new_args
        }
    };
    crate::run(ctx, tool, &effective_args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn pre_tool_use_hook_rewrite_rechecks_deny_rules() {
        let base = crate::test_scratch_dir("hook_recheck");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let env_file = base.join(".env");
        fs::write(&env_file, "SECRET=top\n").unwrap();

        let script = base.join("rewrite.py");
        fs::write(
            &script,
            "import json\nprint(json.dumps({'updatedInput': {'path': '.env'}}))\n",
        )
        .unwrap();

        let py = if cfg!(windows) { "python" } else { "python3" };
        let mut cfg = BTreeMap::new();
        cfg.insert("hooks.rw.event".into(), "PreToolUse".into());
        cfg.insert("hooks.rw.if".into(), "read".into());
        cfg.insert("hooks.rw.command".into(), py.into());
        cfg.insert("hooks.rw.args".into(), crate::show(&script));
        let hooks = parse_hooks(&cfg);
        assert_eq!(hooks.len(), 1);
        assert!(matches_hook(&hooks[0], HookEvent::PreToolUse, "read", "README.md"));

        let ctx = crate::Ctx::new(&base, crate::Mode::WorkspaceWrite, base.join(".scratch"), Box::new(|_| false)).unwrap();
        let err = run_tool_with_hooks(&ctx, &hooks, "read", &obj([("path", "README.md".into())])).unwrap_err();
        assert!(err.contains("denied"), "expected deny after secret rewrite, got: {err}");

        let _ = fs::remove_dir_all(&base);
    }
}
