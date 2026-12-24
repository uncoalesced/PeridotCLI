// Engineered by uncoalesced
//! Model arena (`peridot arena`): isolated `git worktree` benchmarking across 2+ models.

use crate::{custom_env_keys, engine, home, load_config, orchestrate};
use agent::verify::{run_verify, VerifyCheckResult, VerifyConfig, VerifyState};
use pjson::{obj, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const DEFAULT_TIMEOUT_S: u64 = 120;
const DEFAULT_MAX_TURNS: usize = 20;
const MAX_ARENA_PIPE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateSpec {
    pub provider: String,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaArgs {
    pub models: Vec<CandidateSpec>,
    pub cd: Option<String>,
    pub allow_dirty: bool,
    pub apply: bool,
    pub timeout_s: u64,
    pub max_turns: usize,
    pub json: bool,
    pub prompt: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateResult {
    pub index: usize,
    pub spec: CandidateSpec,
    pub verify_state: VerifyState,
    pub exec_ok: bool,
    pub exec_error: Option<String>,
    pub patch_lines: usize,
    pub wall_ms: u64,
    pub usage: orchestrate::TaskUsage,
    pub diff: String,
    pub checks: Vec<VerifyCheckResult>,
}

impl CandidateResult {
    pub fn effective_verify_state(&self) -> VerifyState {
        if self.exec_ok {
            self.verify_state
        } else {
            VerifyState::Failed
        }
    }

    pub fn total_tokens(&self) -> u64 {
        self.usage.input.saturating_add(self.usage.output)
    }

    pub fn status_label(&self) -> String {
        if let Some(err) = &self.exec_error {
            let single = err.lines().next().unwrap_or(err.as_str()).trim();
            if single.is_empty() {
                "exec failed".into()
            } else {
                single.to_string()
            }
        } else if !self.exec_ok {
            "exec failed".into()
        } else {
            match self.verify_state {
                VerifyState::Verified => "ok".into(),
                VerifyState::PartiallyVerified => "partial verify".into(),
                VerifyState::Unverified => "unverified".into(),
                VerifyState::Failed => "verify failed".into(),
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArenaReport {
    pub run_id: String,
    pub repo_root: PathBuf,
    pub diff_path: PathBuf,
    pub applied: bool,
    pub sequential: bool,
    pub warnings: Vec<String>,
    pub results: Vec<CandidateResult>,
}

impl ArenaReport {
    pub fn winner(&self) -> Option<&CandidateResult> {
        self.results.first()
    }

    pub fn any_viable(&self) -> bool {
        self.results
            .iter()
            .any(|r| r.exec_ok && r.effective_verify_state() != VerifyState::Failed)
    }

    pub fn to_json(&self) -> Value {
        let items: Vec<Value> = self
            .results
            .iter()
            .enumerate()
            .map(|(rank_idx, r)| {
                let mut m = BTreeMap::new();
                m.insert("rank".to_string(), Value::Int((rank_idx + 1) as i64));
                m.insert("candidate".to_string(), r.spec.label.as_str().into());
                m.insert("provider".to_string(), r.spec.provider.as_str().into());
                m.insert(
                    "model".to_string(),
                    r.spec
                        .model
                        .as_deref()
                        .map(Value::from)
                        .unwrap_or(Value::Null),
                );
                m.insert(
                    "base_url".to_string(),
                    r.spec
                        .base_url
                        .as_deref()
                        .map(Value::from)
                        .unwrap_or(Value::Null),
                );
                m.insert(
                    "verify".to_string(),
                    r.effective_verify_state().as_str().into(),
                );
                m.insert("exec_ok".to_string(), r.exec_ok.into());
                m.insert("patch_lines".to_string(), Value::Int(r.patch_lines as i64));
                m.insert("wall_ms".to_string(), Value::Int(r.wall_ms as i64));
                m.insert(
                    "input_tokens".to_string(),
                    Value::Int(r.usage.input as i64),
                );
                m.insert(
                    "output_tokens".to_string(),
                    Value::Int(r.usage.output as i64),
                );
                m.insert("tokens".to_string(), Value::Int(r.total_tokens() as i64));
                m.insert("status".to_string(), r.status_label().into());
                m.insert(
                    "error".to_string(),
                    r.exec_error
                        .as_deref()
                        .map(Value::from)
                        .unwrap_or(Value::Null),
                );
                Value::Obj(m)
            })
            .collect();

        obj([
            ("ok", self.any_viable().into()),
            ("run_id", self.run_id.as_str().into()),
            ("repo_root", tools::show(&self.repo_root).into()),
            (
                "winner",
                self.winner()
                    .map(|w| Value::from(w.spec.label.as_str()))
                    .unwrap_or(Value::Null),
            ),
            ("diff_path", tools::show(&self.diff_path).into()),
            ("applied", self.applied.into()),
            ("sequential", self.sequential.into()),
            ("warnings", pjson::strs(&self.warnings)),
            ("results", Value::Arr(items)),
        ])
    }
}

/// Parse a single candidate spec (`[providers.NAME]`, `provider:model`, `provider`, with optional `@url`).
pub fn parse_candidate_spec(raw: &str) -> Result<CandidateSpec, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty candidate spec".into());
    }
    let (pm_raw, base_url) = match trimmed.rsplit_once('@') {
        Some((left, right)) => {
            let l = left.trim();
            let u = right.trim();
            if l.is_empty() {
                return Err(format!("invalid candidate spec '{trimmed}': missing provider before '@'"));
            }
            if u.is_empty() {
                return Err(format!("invalid candidate spec '{trimmed}': missing URL after '@'"));
            }
            (l, Some(u.to_string()))
        }
        None => (trimmed, None),
    };

    let pm = if let Some(inner) = pm_raw
        .strip_prefix("[providers.")
        .and_then(|s| s.strip_suffix(']'))
    {
        inner.trim()
    } else {
        pm_raw
    };
    if pm.is_empty() {
        return Err(format!("invalid candidate spec '{trimmed}': empty provider"));
    }

    let (provider, model) = if let Some((p, m)) = pm.split_once(':') {
        let p_trim = p.trim();
        let m_trim = m.trim();
        if p_trim.is_empty() {
            return Err(format!("invalid candidate spec '{trimmed}': empty provider before ':'"));
        }
        if m_trim.is_empty() {
            return Err(format!("invalid candidate spec '{trimmed}': empty model after ':'"));
        }
        (p_trim.to_string(), Some(m_trim.to_string()))
    } else {
        (pm.to_string(), None)
    };

    let label = match &model {
        Some(m) => format!("{provider}:{m}"),
        None => provider.clone(),
    };

    Ok(CandidateSpec {
        provider,
        model,
        base_url,
        label,
    })
}

fn disambiguate_labels(specs: &mut [CandidateSpec]) {
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for s in specs.iter() {
        *counts.entry(s.label.clone()).or_insert(0) += 1;
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for s in specs.iter_mut() {
        if counts.get(&s.label).copied().unwrap_or(0) > 1 {
            let occ = seen.entry(s.label.clone()).or_insert(0);
            *occ += 1;
            if let Some(url) = &s.base_url {
                s.label = format!("{}@{url}", s.label);
            } else {
                s.label = format!("{}#{occ}", s.label);
            }
        }
    }
}

/// Parse `;`-delimited candidate specs (requiring at least 2 candidates).
pub fn parse_models_list(raw: &str) -> Result<Vec<CandidateSpec>, String> {
    let mut out = Vec::new();
    for part in raw.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        out.push(parse_candidate_spec(part)?);
    }
    if out.len() < 2 {
        return Err("arena requires at least 2 candidate models (--models spec1;spec2)".into());
    }
    disambiguate_labels(&mut out);
    Ok(out)
}

pub fn parse_arena_args(argv: &[String]) -> Result<ArenaArgs, String> {
    let mut raw_models: Vec<String> = Vec::new();
    let mut cd: Option<String> = None;
    let mut allow_dirty = false;
    let mut apply = false;
    let mut timeout_s = DEFAULT_TIMEOUT_S;
    let mut max_turns = DEFAULT_MAX_TURNS;
    let mut json = false;
    let mut words: Vec<String> = Vec::new();
    let mut saw_stdin = false;

    let mut it = argv.iter();
    while let Some(x) = it.next() {
        let mut val = |name: &str| it.next().cloned().ok_or_else(|| format!("{name} needs a value"));
        match x.as_str() {
            "--models" => raw_models.push(val(x)?),
            "--cd" => cd = Some(val(x)?),
            "--allow-dirty" => allow_dirty = true,
            "--apply" => apply = true,
            "--timeout-s" => {
                let n: u64 = val(x)?
                    .parse()
                    .map_err(|_| "--timeout-s needs a positive integer")?;
                if n == 0 {
                    return Err("--timeout-s must be >= 1".into());
                }
                timeout_s = n;
            }
            "--max-turns" => {
                let n: usize = val(x)?
                    .parse()
                    .map_err(|_| "--max-turns needs a positive integer")?;
                if n == 0 {
                    return Err("--max-turns must be >= 1".into());
                }
                max_turns = n;
            }
            "--json" => json = true,
            "-" => {
                if !words.is_empty() || saw_stdin {
                    return Err("unexpected '-' alongside prompt arguments".into());
                }
                saw_stdin = true;
                words.push("-".into());
            }
            s if s.starts_with("--") => return Err(format!("unknown option {s}")),
            s => {
                if saw_stdin {
                    return Err(format!("unexpected extra argument '{s}' after '-'"));
                }
                words.push(s.to_string());
            }
        }
    }

    if raw_models.is_empty() {
        return Err("missing --models <spec1;spec2>".into());
    }
    let models = parse_models_list(&raw_models.join(";"))?;

    let prompt = words.join(" ");
    if prompt.trim().is_empty() {
        return Err("missing prompt".into());
    }

    Ok(ArenaArgs {
        models,
        cd,
        allow_dirty,
        apply,
        timeout_s,
        max_turns,
        json,
        prompt,
    })
}

pub fn resolve_scratch_dir(cfg: &BTreeMap<String, String>) -> PathBuf {
    cfg.get("defaults.scratch_dir")
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var("PERIDOT_CLI_SCRATCH")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from)
        })
        .unwrap_or_else(home::tmp_dir)
}

fn resolve_candidate_kind(cfg: &BTreeMap<String, String>, spec: &CandidateSpec) -> String {
    if spec.provider.eq_ignore_ascii_case("local") {
        return engine::resolve_local_engine_kind(cfg);
    }
    if let Some(kind) = cfg.get(&format!("providers.{}.kind", spec.provider)) {
        return kind.trim().to_string();
    }
    spec.provider.clone()
}

pub fn has_local_candidate(cfg: &BTreeMap<String, String>, candidates: &[CandidateSpec]) -> bool {
    candidates.iter().any(|c| {
        if c.provider.eq_ignore_ascii_case("local") {
            return true;
        }
        let kind = resolve_candidate_kind(cfg, c);
        engine::is_local_kind(&kind) || kind.eq_ignore_ascii_case("local")
    })
}

fn resolve_exec_provider_arg(cfg: &BTreeMap<String, String>, spec: &CandidateSpec) -> String {
    if spec.provider.eq_ignore_ascii_case("local")
        && !cfg.contains_key("providers.local.kind")
    {
        engine::resolve_local_engine_kind(cfg)
    } else {
        spec.provider.clone()
    }
}

pub struct WorktreeGuard {
    repo_root: PathBuf,
    worktree_path: PathBuf,
}

impl WorktreeGuard {
    pub fn create(repo_root: &Path, worktree_path: &Path) -> Result<Self, String> {
        if let Some(parent) = worktree_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create worktree parent {}: {e}", tools::show(parent)))?;
        }
        if worktree_path.exists() {
            let _ = fs::remove_dir_all(worktree_path);
        }
        let repo_s = tools::show(repo_root);
        let wt_s = tools::show(worktree_path);
        let out = Command::new("git")
            .args(["-C", &repo_s, "worktree", "add", "--detach", &wt_s, "HEAD"])
            .output()
            .map_err(|e| format!("failed to spawn git worktree add: {e}"))?;
        if !out.status.success() {
            let _ = fs::remove_dir_all(worktree_path);
            let _ = Command::new("git")
                .args(["-C", &repo_s, "worktree", "prune"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(format!("git worktree add failed for {wt_s}: {err}"));
        }
        Ok(Self {
            repo_root: repo_root.to_path_buf(),
            worktree_path: worktree_path.to_path_buf(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.worktree_path
    }
}

impl Drop for WorktreeGuard {
    fn drop(&mut self) {
        let repo_s = tools::show(&self.repo_root);
        let wt_s = tools::show(&self.worktree_path);
        let _ = Command::new("git")
            .args(["-C", &repo_s, "worktree", "remove", "--force", &wt_s])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if self.worktree_path.exists() {
            let _ = fs::remove_dir_all(&self.worktree_path);
        }
        let _ = Command::new("git")
            .args(["-C", &repo_s, "worktree", "prune"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn slugify_label(label: &str) -> String {
    let mut s: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .take(32)
        .collect();
    if s.is_empty() {
        s.push_str("model");
    }
    s
}

pub fn count_patch_lines(diff: &str) -> usize {
    diff.lines()
        .filter(|line| {
            (line.starts_with('+') && !line.starts_with("+++"))
                || (line.starts_with('-') && !line.starts_with("---"))
        })
        .count()
}

pub fn state_rank(state: VerifyState) -> u8 {
    match state {
        VerifyState::Verified => 0,
        VerifyState::PartiallyVerified => 1,
        VerifyState::Unverified => 2,
        VerifyState::Failed => 3,
    }
}

pub fn rank_results(results: &mut [CandidateResult]) {
    results.sort_by_key(|r| {
        (
            state_rank(r.effective_verify_state()),
            !r.exec_ok,
            r.patch_lines,
            r.wall_ms,
            r.total_tokens(),
            r.index,
        )
    });
}

fn spawn_pipe_drain(pipe: Option<Box<dyn Read + Send>>) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(mut r) = pipe {
            let mut chunk = [0u8; 8192];
            loop {
                match r.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let avail = MAX_ARENA_PIPE_BYTES.saturating_sub(buf.len());
                        if avail > 0 {
                            buf.extend_from_slice(&chunk[..n.min(avail)]);
                        }
                    }
                }
            }
        }
        buf
    })
}

fn run_candidate_exec(
    spec: &CandidateSpec,
    cfg: &BTreeMap<String, String>,
    prompt: &str,
    worktree: &Path,
    exe: &Path,
    child_depth: &str,
    timeout_s: u64,
    max_turns: usize,
) -> (bool, Option<String>, orchestrate::TaskUsage) {
    let provider_arg = resolve_exec_provider_arg(cfg, spec);
    let mut cmd = Command::new(exe);
    cmd.args([
        "exec",
        "--json",
        "--mode",
        "workspace-write",
        "--no-delegate",
        "--cd",
    ]);
    cmd.arg(worktree);
    cmd.args(["--provider", &provider_arg]);
    if let Some(m) = &spec.model {
        cmd.args(["--model", m]);
    }
    if let Some(u) = &spec.base_url {
        cmd.args(["--base-url", u]);
    }
    cmd.args(["--max-turns", &max_turns.to_string()]);
    cmd.arg("-");
    cmd.env("PERIDOT_SUBAGENT_DEPTH", child_depth);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            return (
                false,
                Some(format!("failed to spawn child '{}': {e}", spec.label)),
                orchestrate::TaskUsage::default(),
            )
        }
    };

    let out_t = spawn_pipe_drain(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err_t = spawn_pipe_drain(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));

    if let Some(mut stdin) = child.stdin.take() {
        let bytes = prompt.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }

    let start = Instant::now();
    let timeout = Duration::from_secs(timeout_s.max(1));
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => {
                if start.elapsed() > timeout {
                    tools::kill_process_tree(&mut child);
                    break None;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                tools::kill_process_tree(&mut child);
                let _ = out_t.join();
                let _ = err_t.join();
                return (
                    false,
                    Some(format!("wait error: {e}")),
                    orchestrate::TaskUsage::default(),
                );
            }
        }
    };

    let stdout_bytes = out_t.join().unwrap_or_default();
    let stderr_bytes = err_t.join().unwrap_or_default();
    let stdout_str = String::from_utf8_lossy(&stdout_bytes);
    let stderr_str = String::from_utf8_lossy(&stderr_bytes);

    let Some(exit_status) = status else {
        return (
            false,
            Some(format!("timed out after {timeout_s}s")),
            orchestrate::TaskUsage::default(),
        );
    };

    let (final_text, error_msg, usage) = orchestrate::parse_exec_jsonl_output(&stdout_str);
    if !exit_status.success() {
        let detail = error_msg
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let t = stderr_str.trim();
                (!t.is_empty()).then(|| t.to_string())
            })
            .unwrap_or_else(|| format!("exited with {exit_status}"));
        return (false, Some(detail), usage);
    }

    if final_text.is_none() {
        let detail = error_msg
            .unwrap_or_else(|| "exited 0 without emitting a 'final' event".to_string());
        return (false, Some(detail), usage);
    }

    (true, None, usage)
}

fn capture_worktree_diff(worktree: &Path) -> String {
    let wt_s = tools::show(worktree);
    let _ = Command::new("git")
        .args(["-C", &wt_s, "add", "-N", "."])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match Command::new("git")
        .args(["-C", &wt_s, "diff", "HEAD"])
        .output()
    {
        Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
        _ => String::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn run_single_candidate(
    index: usize,
    spec: &CandidateSpec,
    cfg: &BTreeMap<String, String>,
    repo_root: &Path,
    scratch: &Path,
    run_id: &str,
    prompt: &str,
    exe: &Path,
    child_depth: &str,
    timeout_s: u64,
    max_turns: usize,
) -> CandidateResult {
    let start = Instant::now();
    let wt_path = scratch.join(format!(
        "arena-{run_id}-{index}-{}",
        slugify_label(&spec.label)
    ));
    let guard = match WorktreeGuard::create(repo_root, &wt_path) {
        Ok(g) => g,
        Err(e) => {
            return CandidateResult {
                index,
                spec: spec.clone(),
                verify_state: VerifyState::Failed,
                exec_ok: false,
                exec_error: Some(e),
                patch_lines: 0,
                wall_ms: start.elapsed().as_millis() as u64,
                usage: orchestrate::TaskUsage::default(),
                diff: String::new(),
                checks: Vec::new(),
            };
        }
    };

    let (exec_ok, exec_error, usage) = run_candidate_exec(
        spec,
        cfg,
        prompt,
        guard.path(),
        exe,
        child_depth,
        timeout_s,
        max_turns,
    );

    let diff = capture_worktree_diff(guard.path());
    let patch_lines = count_patch_lines(&diff);

    let (verify_state, checks) = if exec_ok {
        let mut verify_cfg = VerifyConfig::from_config(cfg);
        verify_cfg.enabled = true;
        if verify_cfg.commands.is_empty() {
            verify_cfg.allow_auto = true;
        }
        match tools::Ctx::new(
            guard.path(),
            tools::Mode::WorkspaceWrite,
            scratch.to_path_buf(),
            Box::new(|_| false),
        ) {
            Ok(mut vctx) => {
                vctx.secret_vars.extend(custom_env_keys(cfg));
                let rep = run_verify(&vctx, &verify_cfg, false);
                (rep.state, rep.checks)
            }
            Err(e) => {
                return CandidateResult {
                    index,
                    spec: spec.clone(),
                    verify_state: VerifyState::Failed,
                    exec_ok: false,
                    exec_error: Some(format!("verify setup failed: {e}")),
                    patch_lines,
                    wall_ms: start.elapsed().as_millis() as u64,
                    usage,
                    diff,
                    checks: Vec::new(),
                };
            }
        }
    } else {
        (VerifyState::Failed, Vec::new())
    };

    let wall_ms = start.elapsed().as_millis() as u64;
    drop(guard);

    CandidateResult {
        index,
        spec: spec.clone(),
        verify_state,
        exec_ok,
        exec_error,
        patch_lines,
        wall_ms,
        usage,
        diff,
        checks,
    }
}

fn check_git_repo_and_dirty(root: &Path, allow_dirty: bool) -> Result<(PathBuf, Option<String>), String> {
    let root_s = tools::show(root);
    let top_out = Command::new("git")
        .args(["-C", &root_s, "rev-parse", "--show-toplevel"])
        .output()
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !top_out.status.success() {
        return Err("arena requires a git repository (--cd must be inside a git work tree)".into());
    }
    let top_str = String::from_utf8_lossy(&top_out.stdout).trim().to_string();
    if top_str.is_empty() {
        return Err("arena could not resolve git repository root".into());
    }
    let repo_root = PathBuf::from(tools::show(Path::new(&top_str)));

    let repo_s = tools::show(&repo_root);
    let head_out = Command::new("git")
        .args(["-C", &repo_s, "rev-parse", "--verify", "HEAD"])
        .output()
        .map_err(|e| format!("failed to check git HEAD: {e}"))?;
    if !head_out.status.success() {
        return Err("arena requires at least one commit (HEAD must exist)".into());
    }

    let status_out = Command::new("git")
        .args(["-C", &repo_s, "status", "--porcelain"])
        .output()
        .map_err(|e| format!("failed to run git status: {e}"))?;
    if !status_out.status.success() {
        return Err("git status --porcelain failed".into());
    }
    let dirty = !String::from_utf8_lossy(&status_out.stdout).trim().is_empty();
    if dirty && !allow_dirty {
        return Err(
            "workspace has uncommitted edits; commit or stash them, or pass --allow-dirty".into(),
        );
    }
    let warning = if dirty {
        Some("warning: workspace has uncommitted edits; arena worktrees check out HEAD".to_string())
    } else {
        None
    };

    Ok((repo_root, warning))
}

pub fn run_arena_with_cfg(
    args: &ArenaArgs,
    cfg: &BTreeMap<String, String>,
    cwd: &Path,
    exe_override: Option<&Path>,
) -> Result<(i32, ArenaReport), String> {
    let parent_depth = orchestrate::current_subagent_depth();
    if parent_depth >= 1 {
        return Err("arena cannot run inside a subagent".into());
    }

    let root = args
        .cd
        .as_deref()
        .map(PathBuf::from)
        .unwrap_or_else(|| cwd.to_path_buf());
    let (repo_root, warning) = check_git_repo_and_dirty(&root, args.allow_dirty)?;

    let mut warnings = Vec::new();
    if let Some(w) = warning {
        eprintln!("{w}");
        warnings.push(w);
    }

    let scratch = resolve_scratch_dir(cfg);
    fs::create_dir_all(&scratch)
        .map_err(|e| format!("failed to create scratch dir {}: {e}", tools::show(&scratch)))?;

    let exe = match exe_override {
        Some(p) => p.to_path_buf(),
        None => std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?,
    };
    let child_depth = (parent_depth + 1).to_string();
    let run_id = agent::session::mint_id();
    let sequential = has_local_candidate(cfg, &args.models);

    let mut results = if sequential {
        let mut out = Vec::with_capacity(args.models.len());
        for (idx, spec) in args.models.iter().enumerate() {
            out.push(run_single_candidate(
                idx,
                spec,
                cfg,
                &repo_root,
                &scratch,
                &run_id,
                &args.prompt,
                &exe,
                &child_depth,
                args.timeout_s,
                args.max_turns,
            ));
        }
        out
    } else {
        std::thread::scope(|s| {
            let handles: Vec<_> = args
                .models
                .iter()
                .enumerate()
                .map(|(idx, spec)| {
                    let repo_ref = repo_root.as_path();
                    let scratch_ref = scratch.as_path();
                    let run_id_ref = run_id.as_str();
                    let prompt_ref = args.prompt.as_str();
                    let exe_ref = exe.as_path();
                    let depth_ref = child_depth.as_str();
                    s.spawn(move || {
                        run_single_candidate(
                            idx,
                            spec,
                            cfg,
                            repo_ref,
                            scratch_ref,
                            run_id_ref,
                            prompt_ref,
                            exe_ref,
                            depth_ref,
                            args.timeout_s,
                            args.max_turns,
                        )
                    })
                })
                .collect();
            let mut out = Vec::with_capacity(handles.len());
            for h in handles {
                out.push(h.join().expect("arena candidate thread panicked"));
            }
            out
        })
    };

    rank_results(&mut results);

    let diff_path = scratch.join(format!("arena-{run_id}-winner.diff"));
    let winner_diff = results
        .first()
        .map(|r| r.diff.as_bytes())
        .unwrap_or(&[]);
    tools::write_atomic(&diff_path, winner_diff)?;

    let mut applied = false;
    if args.apply {
        if let Some(winner) = results.first() {
            if !winner.exec_ok || winner.effective_verify_state() == VerifyState::Failed {
                return Err(format!(
                    "refusing to apply patch from failed winner '{}'; diff saved at {}",
                    winner.spec.label,
                    tools::show(&diff_path)
                ));
            }
            if !winner.diff.trim().is_empty() {
                let repo_s = tools::show(&repo_root);
                let diff_s = tools::show(&diff_path);
                let apply_out = Command::new("git")
                    .args(["-C", &repo_s, "apply", &diff_s])
                    .output()
                    .map_err(|e| format!("failed to run git apply: {e}"))?;
                if !apply_out.status.success() {
                    let err = String::from_utf8_lossy(&apply_out.stderr).trim().to_string();
                    return Err(format!(
                        "git apply failed (diff saved at {diff_s}): {err}"
                    ));
                }
                applied = true;
            }
        }
    }

    let report = ArenaReport {
        run_id,
        repo_root,
        diff_path,
        applied,
        sequential,
        warnings,
        results,
    };
    let code = if report.any_viable() { 0 } else { 1 };
    Ok((code, report))
}

pub fn format_arena_report(report: &ArenaReport) -> String {
    let mut lines = Vec::new();
    for w in &report.warnings {
        lines.push(w.clone());
    }
    let mode = if report.sequential {
        "sequential"
    } else {
        "parallel"
    };
    lines.push(format!(
        "arena: {} candidates (run_id={}, mode={mode})",
        report.results.len(),
        report.run_id
    ));
    let cand_w = report
        .results
        .iter()
        .map(|r| r.spec.label.len())
        .max()
        .unwrap_or(9)
        .max("candidate".len());
    lines.push(format!(
        "{:<4}  {:<cand_w$}  {:<18}  {:>11}  {:>8}  {:>8}  {}",
        "rank", "candidate", "verify", "patch_lines", "wall_ms", "tokens", "status"
    ));
    for (idx, r) in report.results.iter().enumerate() {
        lines.push(format!(
            "{:<4}  {:<cand_w$}  {:<18}  {:>11}  {:>8}  {:>8}  {}",
            idx + 1,
            r.spec.label,
            r.effective_verify_state().as_str(),
            r.patch_lines,
            r.wall_ms,
            r.total_tokens(),
            r.status_label(),
        ));
    }
    if let Some(w) = report.winner() {
        lines.push(format!("winner: {}", w.spec.label));
    }
    lines.push(format!("diff: {}", tools::show(&report.diff_path)));
    if report.applied {
        lines.push(format!("applied: {}", tools::show(&report.repo_root)));
    }
    lines.join("\n")
}

pub fn arena_cmd_with_cfg(
    argv: &[String],
    cfg: &BTreeMap<String, String>,
    cwd: &Path,
    exe_override: Option<&Path>,
) -> Result<(i32, String, bool), (bool, String)> {
    let mut a = parse_arena_args(argv).map_err(|e| (false, e))?;
    let json = a.json;
    let fail = |m: String| (json, m);

    if orchestrate::current_subagent_depth() >= 1 {
        return Err(fail("arena cannot run inside a subagent".into()));
    }

    if a.prompt == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| fail(e.to_string()))?;
        if s.trim().is_empty() {
            return Err(fail("missing prompt".into()));
        }
        a.prompt = s;
    }

    let (code, report) = run_arena_with_cfg(&a, cfg, cwd, exe_override).map_err(fail)?;
    let out = if json {
        pjson::dumps(&report.to_json())
    } else {
        format_arena_report(&report)
    };
    Ok((code, out, json))
}

pub fn arena_cmd(argv: &[String], cwd: &Path) -> Result<(i32, String, bool), (bool, String)> {
    let cfg = load_config();
    arena_cmd_with_cfg(argv, &cfg, cwd, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git_ok(dir: &Path, args: &[&str]) {
        let dir_s = tools::show(dir);
        let out = Command::new("git")
            .args(["-C", &dir_s])
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: stdout={}, stderr={}",
            args,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn init_temp_git_repo(name: &str) -> PathBuf {
        let root = tools::test_scratch_dir(name);
        let _ = fs::remove_dir_all(&root);
        let repo = root.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git_ok(&repo, &["init"]);
        git_ok(&repo, &["config", "user.name", "Peridot Test"]);
        git_ok(&repo, &["config", "user.email", "test@peridot.local"]);
        git_ok(&repo, &["config", "commit.gpgsign", "false"]);
        fs::write(repo.join("README.md"), "hello\n").unwrap();
        git_ok(&repo, &["add", "README.md"]);
        git_ok(&repo, &["commit", "-m", "init"]);
        repo
    }

    #[test]
    fn candidate_parsing_supports_provider_model_url_and_semicolon_lists() {
        let c1 = parse_candidate_spec("anthropic:claude-opus-5-5").unwrap();
        assert_eq!(c1.provider, "anthropic");
        assert_eq!(c1.model.as_deref(), Some("claude-opus-5-5"));
        assert_eq!(c1.base_url, None);
        assert_eq!(c1.label, "anthropic:claude-opus-5-5");

        let c2 = parse_candidate_spec("llama-server:mock-a@http://127.0.0.1:12345").unwrap();
        assert_eq!(c2.provider, "llama-server");
        assert_eq!(c2.model.as_deref(), Some("mock-a"));
        assert_eq!(c2.base_url.as_deref(), Some("http://127.0.0.1:12345"));
        assert_eq!(c2.label, "llama-server:mock-a");

        let c3 = parse_candidate_spec("[providers.myproxy]").unwrap();
        assert_eq!(c3.provider, "myproxy");
        assert_eq!(c3.model, None);
        assert_eq!(c3.label, "myproxy");

        let list = parse_models_list("llama-server:a@http://127.0.0.1:1001; openai:gpt-6.2-astra").unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].label, "llama-server:a");
        assert_eq!(list[1].label, "openai:gpt-6.2-astra");

        assert!(parse_models_list("openai:gpt-6.2-astra").is_err());
        assert!(parse_candidate_spec("").is_err());
        assert!(parse_candidate_spec("openai:@http://127.0.0.1:8080").is_err());
        assert!(parse_candidate_spec("openai:gpt@").is_err());
    }

    #[test]
    fn ranking_orders_by_verify_state_exec_ok_patch_lines_wall_ms_tokens() {
        let mk = |index: usize,
                  label: &str,
                  verify_state: VerifyState,
                  exec_ok: bool,
                  patch_lines: usize,
                  wall_ms: u64,
                  tokens: u64| CandidateResult {
            index,
            spec: CandidateSpec {
                provider: "openai".into(),
                model: Some(label.into()),
                base_url: None,
                label: label.into(),
            },
            verify_state,
            exec_ok,
            exec_error: (!exec_ok).then(|| "crashed".into()),
            patch_lines,
            wall_ms,
            usage: orchestrate::TaskUsage {
                input: tokens,
                output: 0,
                cached_input: 0,
                cache_write: 0,
            },
            diff: String::new(),
            checks: Vec::new(),
        };

        let mut results = vec![
            // Crashed candidate with 0 edits must rank below everything that ran!
            mk(0, "crashed-zero", VerifyState::Verified, false, 0, 5, 0),
            mk(1, "failed-verify", VerifyState::Failed, true, 1, 10, 10),
            mk(2, "unverified", VerifyState::Unverified, true, 2, 10, 10),
            mk(3, "partial", VerifyState::PartiallyVerified, true, 2, 10, 10),
            mk(4, "verified-more-tokens", VerifyState::Verified, true, 2, 50, 200),
            mk(5, "verified-slower", VerifyState::Verified, true, 2, 80, 100),
            mk(6, "verified-larger-patch", VerifyState::Verified, true, 5, 10, 50),
            mk(7, "verified-best", VerifyState::Verified, true, 2, 50, 100),
        ];

        rank_results(&mut results);
        let labels: Vec<&str> = results.iter().map(|r| r.spec.label.as_str()).collect();
        assert_eq!(
            labels,
            vec![
                "verified-best",
                "verified-more-tokens",
                "verified-slower",
                "verified-larger-patch",
                "partial",
                "unverified",
                "failed-verify",
                "crashed-zero",
            ]
        );
    }

    #[test]
    fn worktree_guard_cleans_up_on_forced_panic() {
        let repo = init_temp_git_repo("pcli_arena_guard_panic");
        let scratch = repo.parent().unwrap().join("wt");
        let wt_path = scratch.join("arena-panic-0");

        let repo_c = repo.clone();
        let wt_c = wt_path.clone();
        let res = std::panic::catch_unwind(move || {
            let guard = WorktreeGuard::create(&repo_c, &wt_c).unwrap();
            assert!(guard.path().is_dir());
            panic!("simulated arena panic");
        });
        assert!(res.is_err());
        assert!(!wt_path.exists(), "worktree dir still exists after panic");

        let repo_s = tools::show(&repo);
        let out = Command::new("git")
            .args(["-C", &repo_s, "worktree", "list", "--porcelain"])
            .output()
            .unwrap();
        assert!(out.status.success());
        let list = String::from_utf8_lossy(&out.stdout);
        let count = list.lines().filter(|l| l.starts_with("worktree ")).count();
        assert_eq!(count, 1, "unexpected leftover worktrees:\n{list}");

        let _ = fs::remove_dir_all(repo.parent().unwrap());
    }

    #[test]
    fn parse_arena_args_and_local_detection() {
        let v = |s: &[&str]| s.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let parsed = parse_arena_args(&v(&[
            "--models",
            "anthropic:claude-opus-5-5;openai:gpt-6.2-astra",
            "--cd",
            r"E:\Repo",
            "--allow-dirty",
            "--apply",
            "--timeout-s",
            "45",
            "--max-turns",
            "6",
            "--json",
            "fix",
            "tests",
        ]))
        .unwrap();
        assert_eq!(parsed.models.len(), 2);
        assert_eq!(parsed.cd.as_deref(), Some(r"E:\Repo"));
        assert!(parsed.allow_dirty);
        assert!(parsed.apply);
        assert_eq!(parsed.timeout_s, 45);
        assert_eq!(parsed.max_turns, 6);
        assert!(parsed.json);
        assert_eq!(parsed.prompt, "fix tests");

        assert!(!has_local_candidate(&BTreeMap::new(), &parsed.models));
        let local_models = parse_models_list("llama-server:m1;openai:gpt-6.2-astra").unwrap();
        assert!(has_local_candidate(&BTreeMap::new(), &local_models));

        assert!(parse_arena_args(&v(&["fix"])).is_err());
        assert!(parse_arena_args(&v(&["--models", "openai:a", "fix"])).is_err());
        assert!(parse_arena_args(&v(&["--models", "openai:a;openai:b", "--timeout-s", "0", "fix"])).is_err());
    }
}
