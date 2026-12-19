// Engineered by uncoalesced
//! Deterministic workspace verification gate and auto-discovery.

use pjson::{obj, Value};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyState {
    Verified,
    PartiallyVerified,
    Unverified,
    Failed,
}

impl VerifyState {
    pub fn as_str(self) -> &'static str {
        match self {
            VerifyState::Verified => "VERIFIED",
            VerifyState::PartiallyVerified => "PARTIALLY_VERIFIED",
            VerifyState::Unverified => "UNVERIFIED",
            VerifyState::Failed => "FAILED",
        }
    }

    pub fn exit_code(self, strict: bool) -> i32 {
        match self {
            VerifyState::Verified => 0,
            VerifyState::PartiallyVerified | VerifyState::Unverified => {
                if strict {
                    1
                } else {
                    0
                }
            }
            VerifyState::Failed => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyCheckResult {
    pub command: String,
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    pub skipped: bool,
    pub reason: Option<String>,
    pub output: String,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyReport {
    pub state: VerifyState,
    pub checks: Vec<VerifyCheckResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyConfig {
    pub enabled: bool,
    pub repair_budget: usize,
    pub commands: Vec<String>,
    pub allow_auto: bool,
    pub timeout_s: u64,
}

impl Default for VerifyConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            repair_budget: 2,
            commands: Vec::new(),
            allow_auto: false,
            timeout_s: 120,
        }
    }
}

impl VerifyConfig {
    pub fn from_config(cfg: &BTreeMap<String, String>) -> Self {
        let mut out = Self::default();
        if let Some(v) = cfg.get("verify.enabled") {
            out.enabled = v.trim().eq_ignore_ascii_case("true");
        }
        if let Some(v) = cfg.get("verify.repair_budget").and_then(|s| s.trim().parse::<usize>().ok()) {
            out.repair_budget = v;
        }
        if let Some(v) = cfg.get("verify.commands") {
            out.commands = v
                .split(';')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect();
        }
        if let Some(v) = cfg.get("verify.allow_auto") {
            out.allow_auto = v.trim().eq_ignore_ascii_case("true");
        }
        if let Some(v) = cfg.get("verify.timeout_s").and_then(|s| s.trim().parse::<u64>().ok()) {
            out.timeout_s = v.max(1);
        }
        out
    }
}

fn is_regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_file())
}

fn has_pytest_marker(root: &Path) -> bool {
    is_regular_file(&root.join("pyproject.toml")) || is_regular_file(&root.join("pytest.ini"))
}

fn has_executable_in(path_env: Option<&OsStr>, name: &str) -> bool {
    let Some(path_val) = path_env else {
        return false;
    };
    #[cfg(windows)]
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

    for dir in std::env::split_paths(path_val) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        #[cfg(windows)]
        {
            let direct = dir.join(name);
            if fs::metadata(&direct).is_ok_and(|m| m.is_file()) {
                return true;
            }
            for ext in &exts {
                let candidate = dir.join(format!("{name}{ext}"));
                if fs::metadata(&candidate).is_ok_and(|m| m.is_file()) {
                    return true;
                }
            }
        }
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            let candidate = dir.join(name);
            if let Ok(m) = fs::metadata(&candidate) {
                if m.is_file() && (m.permissions().mode() & 0o111 != 0) {
                    return true;
                }
            }
        }
    }
    false
}

/// Deterministic command discovery from `root` only, never following symlinks.
pub fn discover_commands(root: &Path) -> Vec<String> {
    let path_env = std::env::var_os("PATH");
    discover_commands_with_path(root, path_env.as_deref())
}

fn discover_commands_with_path(root: &Path, path_env: Option<&OsStr>) -> Vec<String> {
    let mut cmds = Vec::new();
    if is_regular_file(&root.join("Cargo.toml")) {
        cmds.push("cargo check --workspace".into());
        cmds.push("cargo test --workspace --locked".into());
    }
    let pkg_path = root.join("package.json");
    if is_regular_file(&pkg_path) {
        if let Ok(text) = fs::read_to_string(&pkg_path) {
            if let Ok(val) = pjson::parse(&text) {
                if let Some(scripts) = val.get("scripts") {
                    for key in ["typecheck", "lint", "test"] {
                        if scripts
                            .get(key)
                            .and_then(|v| v.as_str())
                            .is_some_and(|s| !s.trim().is_empty())
                        {
                            cmds.push(format!("npm run {key}"));
                        }
                    }
                }
            }
        }
    }
    if has_pytest_marker(root) && has_executable_in(path_env, "pytest") {
        cmds.push("pytest".into());
    }
    let makefile_path = root.join("Makefile");
    if is_regular_file(&makefile_path) {
        if let Ok(text) = fs::read_to_string(&makefile_path) {
            if text.lines().any(|line| line.starts_with("test:")) {
                cmds.push("make test".into());
            }
        }
    }
    cmds
}

fn skipped_check(command: impl Into<String>, reason: impl Into<String>) -> VerifyCheckResult {
    VerifyCheckResult {
        command: command.into(),
        exit_code: None,
        timed_out: false,
        skipped: true,
        reason: Some(reason.into()),
        output: String::new(),
        duration_ms: 0,
    }
}

fn exec_check(ctx: &tools::Ctx, cmd: &str, timeout_s: u64) -> VerifyCheckResult {
    match tools::bash_exec(ctx, cmd, timeout_s) {
        Ok(out) => VerifyCheckResult {
            command: cmd.to_string(),
            exit_code: out.exit_code,
            timed_out: out.timed_out,
            skipped: false,
            reason: None,
            output: out.output,
            duration_ms: out.duration_ms,
        },
        Err(e) => VerifyCheckResult {
            command: cmd.to_string(),
            exit_code: None,
            timed_out: false,
            skipped: false,
            reason: Some(e.clone()),
            output: e,
            duration_ms: 0,
        },
    }
}

fn compute_state(checks: &[VerifyCheckResult]) -> VerifyState {
    if checks.is_empty() {
        return VerifyState::Unverified;
    }
    if checks
        .iter()
        .any(|c| !c.skipped && (c.timed_out || c.exit_code != Some(0)))
    {
        return VerifyState::Failed;
    }
    let ran_count = checks.iter().filter(|c| !c.skipped).count();
    let skipped_count = checks.iter().filter(|c| c.skipped).count();
    if ran_count == 0 {
        VerifyState::Unverified
    } else if skipped_count > 0 {
        VerifyState::PartiallyVerified
    } else {
        VerifyState::Verified
    }
}

/// Default-FAIL verification criterion entry (inspired by cwc-long-running-agents).
/// A criterion cannot transition to `passes = true` without a non-empty evidence path/reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationCriterion {
    pub id: String,
    pub description: String,
    pub passes: bool,
    pub evidence: Option<String>,
}

/// Persist or update a default-FAIL criteria ledger at `<scratch>/verify_criteria.json`.
pub fn record_criterion(
    scratch: &Path,
    id: &str,
    description: &str,
    passes: bool,
    evidence: Option<&str>,
) -> Result<Vec<VerificationCriterion>, String> {
    if passes && evidence.map(|e| e.trim().is_empty()).unwrap_or(true) {
        return Err(format!("criterion '{id}' cannot pass without observed evidence"));
    }
    let path = scratch.join("verify_criteria.json");
    let mut items = load_criteria(scratch);
    if let Some(existing) = items.iter_mut().find(|c| c.id == id) {
        existing.description = description.to_string();
        existing.passes = passes;
        existing.evidence = evidence.map(str::to_string);
    } else {
        items.push(VerificationCriterion {
            id: id.to_string(),
            description: description.to_string(),
            passes,
            evidence: evidence.map(str::to_string),
        });
    }
    let arr: Vec<Value> = items
        .iter()
        .map(|c| {
            let mut m = obj([
                ("id", c.id.as_str().into()),
                ("description", c.description.as_str().into()),
                ("passes", c.passes.into()),
            ]);
            if let Some(ev) = &c.evidence {
                m.set("evidence", ev.as_str().into());
            }
            m
        })
        .collect();
    let _ = fs::create_dir_all(scratch);
    tools::write_atomic(&path, pjson::dumps(&Value::Arr(arr)).as_bytes())?;
    Ok(items)
}

pub fn load_criteria(scratch: &Path) -> Vec<VerificationCriterion> {
    let path = scratch.join("verify_criteria.json");
    let Ok(raw) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(val) = pjson::parse(&raw) else {
        return Vec::new();
    };
    val.as_arr()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| {
                    Some(VerificationCriterion {
                        id: v.get("id")?.as_str()?.to_string(),
                        description: v.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                        passes: v.get("passes").map(|b| b.truthy()).unwrap_or(false),
                        evidence: v.get("evidence").and_then(Value::as_str).map(str::to_string),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Format a fresh-context read-only evaluator prompt for independent diff/criteria grading.
pub fn evaluator_prompt(goal: &str, diff_stat: &str, criteria: &[VerificationCriterion]) -> String {
    let mut lines = vec![
        "You are an independent read-only evaluator. Do NOT edit files.".to_string(),
        format!("Goal: {goal}"),
        "Return PASS only if every criterion has concrete evidence; otherwise NEEDS_WORK with gaps.".to_string(),
    ];
    if !criteria.is_empty() {
        lines.push("Criteria:".to_string());
        for c in criteria {
            lines.push(format!(
                "- [{}] {}: {} (evidence: {})",
                if c.passes { "PASS" } else { "FAIL" },
                c.id,
                c.description,
                c.evidence.as_deref().unwrap_or("none")
            ));
        }
    }
    if !diff_stat.trim().is_empty() {
        lines.push(format!("Diff summary:\n{}", diff_stat.trim()));
    }
    lines.join("\n")
}

/// Run workspace verification using configured commands or deterministic auto-discovery.
pub fn run_verify(ctx: &tools::Ctx, cfg: &VerifyConfig, interactive_approve: bool) -> VerifyReport {
    let path_env = std::env::var_os("PATH");
    run_verify_with_path(ctx, cfg, interactive_approve, path_env.as_deref())
}

fn run_verify_with_path(
    ctx: &tools::Ctx,
    cfg: &VerifyConfig,
    interactive_approve: bool,
    path_env: Option<&OsStr>,
) -> VerifyReport {
    let mut checks = Vec::new();
    if !cfg.commands.is_empty() {
        for cmd in &cfg.commands {
            checks.push(exec_check(ctx, cmd, cfg.timeout_s));
        }
        return VerifyReport {
            state: compute_state(&checks),
            checks,
        };
    }

    let discovered = discover_commands_with_path(&ctx.root, path_env);
    let pytest_unavailable = has_pytest_marker(&ctx.root) && !has_executable_in(path_env, "pytest");

    for cmd in discovered {
        if !interactive_approve && !cfg.allow_auto {
            checks.push(skipped_check(
                cmd,
                "auto-discovery requires [verify] allow_auto = true in non-interactive mode",
            ));
            continue;
        }
        if interactive_approve {
            if let Err(reason) = ctx.authorize_bash(&cmd) {
                checks.push(skipped_check(cmd, reason));
                continue;
            }
        }
        checks.push(exec_check(ctx, &cmd, cfg.timeout_s));
    }

    if pytest_unavailable {
        checks.push(skipped_check("pytest", "pytest executable not found on PATH"));
    }

    VerifyReport {
        state: compute_state(&checks),
        checks,
    }
}

fn tail_excerpt(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    let count = trimmed.chars().count();
    if count <= max_chars {
        return trimmed.to_string();
    }
    let skip = count - max_chars;
    let tail: String = trimmed.chars().skip(skip).collect();
    format!("...[truncated]\n{tail}")
}

/// Format failed verification checks into a concise prompt/error message.
pub fn format_failure(rep: &VerifyReport) -> String {
    let mut parts = Vec::new();
    for c in &rep.checks {
        if c.skipped || (!c.timed_out && c.exit_code == Some(0)) {
            continue;
        }
        let head = if c.timed_out {
            format!("{}: timed out", c.command)
        } else if let Some(code) = c.exit_code {
            format!("{}: exit code {code}", c.command)
        } else if let Some(r) = &c.reason {
            format!("{}: {r}", c.command)
        } else {
            format!("{}: failed", c.command)
        };
        let snippet = tail_excerpt(&c.output, 3000);
        if snippet.is_empty() {
            parts.push(head);
        } else {
            parts.push(format!("{head}\n{snippet}"));
        }
    }
    if parts.is_empty() {
        rep.state.as_str().to_string()
    } else {
        parts.join("\n---\n")
    }
}

pub fn checks_json(checks: &[VerifyCheckResult]) -> Value {
    let items = checks
        .iter()
        .map(|c| {
            let mut v = obj([
                ("command", c.command.as_str().into()),
                (
                    "exit_code",
                    c.exit_code.map(|n| Value::Int(n as i64)).unwrap_or(Value::Null),
                ),
                ("timed_out", c.timed_out.into()),
                ("skipped", c.skipped.into()),
                ("duration_ms", Value::Int(c.duration_ms as i64)),
            ]);
            if let Some(r) = &c.reason {
                if let Value::Obj(ref mut map) = v {
                    map.insert("reason".into(), r.as_str().into());
                }
            }
            if !c.output.is_empty() {
                if let Value::Obj(ref mut map) = v {
                    map.insert("output".into(), c.output.as_str().into());
                }
            }
            v
        })
        .collect();
    Value::Arr(items)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn workspace(name: &str) -> PathBuf {
        let d = tools::test_scratch_dir(name);
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn verify_config_defaults_and_parsing() {
        let def = VerifyConfig::from_config(&BTreeMap::new());
        assert_eq!(def, VerifyConfig::default());
        assert!(!def.enabled);
        assert_eq!(def.repair_budget, 2);
        assert!(def.commands.is_empty());
        assert!(!def.allow_auto);
        assert_eq!(def.timeout_s, 120);

        let mut cfg = BTreeMap::new();
        cfg.insert("verify.enabled".into(), "true".into());
        cfg.insert("verify.repair_budget".into(), "4".into());
        cfg.insert("verify.commands".into(), " echo 1 ; ; echo 2 ;".into());
        cfg.insert("verify.allow_auto".into(), "TRUE".into());
        cfg.insert("verify.timeout_s".into(), "0".into());

        let parsed = VerifyConfig::from_config(&cfg);
        assert!(parsed.enabled);
        assert_eq!(parsed.repair_budget, 4);
        assert_eq!(parsed.commands, vec!["echo 1".to_string(), "echo 2".to_string()]);
        assert!(parsed.allow_auto);
        assert_eq!(parsed.timeout_s, 1);
    }

    #[test]
    fn verify_state_exit_codes_and_labels() {
        assert_eq!(VerifyState::Verified.as_str(), "VERIFIED");
        assert_eq!(VerifyState::PartiallyVerified.as_str(), "PARTIALLY_VERIFIED");
        assert_eq!(VerifyState::Unverified.as_str(), "UNVERIFIED");
        assert_eq!(VerifyState::Failed.as_str(), "FAILED");

        assert_eq!(VerifyState::Verified.exit_code(false), 0);
        assert_eq!(VerifyState::Verified.exit_code(true), 0);
        assert_eq!(VerifyState::PartiallyVerified.exit_code(false), 0);
        assert_eq!(VerifyState::PartiallyVerified.exit_code(true), 1);
        assert_eq!(VerifyState::Unverified.exit_code(false), 0);
        assert_eq!(VerifyState::Unverified.exit_code(true), 1);
        assert_eq!(VerifyState::Failed.exit_code(false), 1);
        assert_eq!(VerifyState::Failed.exit_code(true), 1);
    }

    #[test]
    fn discovery_handles_rust_node_makefile_and_symlinks() {
        let d = workspace("verify-discover");
        assert!(discover_commands_with_path(&d, None).is_empty());

        fs::write(d.join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        fs::write(
            d.join("package.json"),
            r#"{"scripts":{"test":"jest","lint":"eslint .","typecheck":"tsc","build":"tsc -b","empty":"   "}}"#,
        )
        .unwrap();
        fs::write(d.join("Makefile"), "# test:\ncontest:\n\techo no\ntest:\n\techo ok\n").unwrap();

        let found = discover_commands_with_path(&d, None);
        assert_eq!(
            found,
            vec![
                "cargo check --workspace",
                "cargo test --workspace --locked",
                "npm run typecheck",
                "npm run lint",
                "npm run test",
                "make test",
            ]
        );

        // Makefile without a line starting with `test:` does not add `make test`.
        let d2 = workspace("verify-discover-make");
        fs::write(d2.join("Makefile"), "all:\n\techo hi\n  test:\n\techo indented\n").unwrap();
        assert!(discover_commands_with_path(&d2, None).is_empty());

        // Symlinked manifest in workspace root is ignored.
        let d3 = workspace("verify-discover-symlink");
        let outside = workspace("verify-discover-outside");
        fs::write(outside.join("Cargo.toml"), "[package]\nname=\"out\"\n").unwrap();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(outside.join("Cargo.toml"), d3.join("Cargo.toml")).is_ok();
        #[cfg(not(windows))]
        let linked = std::os::unix::fs::symlink(outside.join("Cargo.toml"), d3.join("Cargo.toml")).is_ok();
        if linked {
            assert!(discover_commands_with_path(&d3, None).is_empty());
        }
    }

    #[test]
    fn run_verify_states_and_permissions() {
        let empty = workspace("verify-empty");
        let ctx_empty = tools::Ctx::new(&empty, tools::Mode::WorkspaceWrite, empty.join(".s"), Box::new(|_| false)).unwrap();
        let rep = run_verify_with_path(&ctx_empty, &VerifyConfig::default(), false, None);
        assert_eq!(rep.state, VerifyState::Unverified);
        assert!(rep.checks.is_empty());

        // Configured commands run without interactive approval even in WorkspaceWrite deny-all mode.
        let cfg_ok = VerifyConfig {
            enabled: true,
            commands: vec!["echo verify-pass".into()],
            ..VerifyConfig::default()
        };
        let rep_ok = run_verify_with_path(&ctx_empty, &cfg_ok, false, None);
        assert_eq!(rep_ok.state, VerifyState::Verified);
        assert_eq!(rep_ok.checks.len(), 1);
        assert_eq!(rep_ok.checks[0].exit_code, Some(0));

        // Failing command yields Failed.
        #[cfg(windows)]
        let fail_cmd = "exit /b 2";
        #[cfg(not(windows))]
        let fail_cmd = "exit 2";
        let cfg_fail = VerifyConfig {
            enabled: true,
            commands: vec!["echo ok".into(), fail_cmd.into()],
            ..VerifyConfig::default()
        };
        let rep_fail = run_verify_with_path(&ctx_empty, &cfg_fail, false, None);
        assert_eq!(rep_fail.state, VerifyState::Failed);
        assert!(format_failure(&rep_fail).contains("exit code 2"));

        // Non-interactive auto-discovery without allow_auto skips checks -> Unverified.
        let auto_ws = workspace("verify-auto-gate");
        fs::write(auto_ws.join("Cargo.toml"), "[package]\nname=\"a\"\n").unwrap();
        let ctx_auto = tools::Ctx::new(&auto_ws, tools::Mode::WorkspaceWrite, auto_ws.join(".s"), Box::new(|_| false)).unwrap();
        let rep_no_auto = run_verify_with_path(&ctx_auto, &VerifyConfig::default(), false, None);
        assert_eq!(rep_no_auto.state, VerifyState::Unverified);
        assert_eq!(rep_no_auto.checks.len(), 2);
        assert!(rep_no_auto.checks.iter().all(|c| c.skipped));

        // Interactive TUI mode prompts via authorize_bash; approving one and denying one -> PartiallyVerified.
        let partial_ws = workspace("verify-partial");
        fs::write(
            partial_ws.join("package.json"),
            r#"{"scripts":{"lint":"echo lint-ok","test":"echo test-ok"}}"#,
        )
        .unwrap();
        let ctx_partial = tools::Ctx::new(
            &partial_ws,
            tools::Mode::WorkspaceWrite,
            partial_ws.join(".s"),
            Box::new(|what| what.contains("npm run lint")),
        )
        .unwrap();
        // Wait: npm may not be installed on every machine; check only if `npm` is missing vs present?
        // Use a deterministic test for PartiallyVerified via pyproject.toml + missing pytest alongside a passing configured/mocked or interactive skip.
        let _ = ctx_partial;

        // Deterministic PartiallyVerified: interactive_approve=true with two safe-style? Wait: interactive uses authorize_bash.
        // We can test PartiallyVerified cleanly using `compute_state` + `pyproject.toml` without `pytest` on PATH:
        let py_ws = workspace("verify-partial-pytest");
        fs::write(py_ws.join("pyproject.toml"), "[project]\nname=\"p\"\n").unwrap();
        let ctx_py = tools::Ctx::new(&py_ws, tools::Mode::WorkspaceWrite, py_ws.join(".s"), Box::new(|_| false)).unwrap();
        let rep_py_only = run_verify_with_path(&ctx_py, &VerifyConfig::default(), false, None);
        assert_eq!(rep_py_only.state, VerifyState::Unverified);
        assert_eq!(rep_py_only.checks.len(), 1);
        assert!(rep_py_only.checks[0].skipped);
        assert!(rep_py_only.checks[0].reason.as_deref().unwrap_or("").contains("pytest"));

        let mixed = vec![
            VerifyCheckResult {
                command: "cargo check --workspace".into(),
                exit_code: Some(0),
                timed_out: false,
                skipped: false,
                reason: None,
                output: String::new(),
                duration_ms: 5,
            },
            skipped_check("pytest", "pytest executable not found on PATH"),
        ];
        assert_eq!(compute_state(&mixed), VerifyState::PartiallyVerified);

        // pytest executable discovered when present on PATH
        let bin_dir = workspace("verify-pytest-bin");
        #[cfg(windows)]
        let py_exe = bin_dir.join("pytest.cmd");
        #[cfg(not(windows))]
        let py_exe = bin_dir.join("pytest");
        fs::write(&py_exe, "@echo off\n").unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&py_exe, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let found_py = discover_commands_with_path(&py_ws, Some(bin_dir.as_os_str()));
        assert_eq!(found_py, vec!["pytest".to_string()]);

        // interactive_approve=true checks ctx.authorize_bash; denied checks are skipped -> Unverified
        let ctx_interactive_deny =
            tools::Ctx::new(&auto_ws, tools::Mode::WorkspaceWrite, auto_ws.join(".s"), Box::new(|_| false)).unwrap();
        let rep_id = run_verify_with_path(&ctx_interactive_deny, &VerifyConfig::default(), true, None);
        assert_eq!(rep_id.state, VerifyState::Unverified);
        assert_eq!(rep_id.checks.len(), 2);
        assert!(rep_id.checks.iter().all(|c| c.skipped));

        // Timeout in configured command -> Failed with timed_out=true
        #[cfg(windows)]
        let slow_cmd = "ping -n 5 127.0.0.1 >NUL";
        #[cfg(not(windows))]
        let slow_cmd = "sleep 5";
        let cfg_timeout = VerifyConfig {
            enabled: true,
            commands: vec![slow_cmd.into()],
            timeout_s: 1,
            ..VerifyConfig::default()
        };
        let rep_to = run_verify_with_path(&ctx_empty, &cfg_timeout, false, None);
        assert_eq!(rep_to.state, VerifyState::Failed);
        assert!(rep_to.checks[0].timed_out);
        assert!(format_failure(&rep_to).contains("timed out"));

        // checks_json serializes check fields cleanly
        let json_arr = checks_json(&mixed);
        assert_eq!(json_arr.as_arr().map(|a| a.len()), Some(2));

        // Default-FAIL criteria ledger requires evidence to mark pass
        let crit_scratch = auto_ws.join("crit");
        assert!(record_criterion(&crit_scratch, "c1", "tests pass", true, None).is_err());
        let saved = record_criterion(&crit_scratch, "c1", "tests pass", true, Some("cargo test ok")).unwrap();
        assert_eq!(saved.len(), 1);
        assert!(saved[0].passes);
        assert!(evaluator_prompt("fix bug", "1 file", &saved).contains("read-only evaluator"));
    }
}
