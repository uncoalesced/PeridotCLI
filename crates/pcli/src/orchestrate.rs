// Engineered by uncoalesced
//! Process-based read-only subagent execution and `TaskGraph` parallel DAG orchestration.

use crate::engine;
use pjson::{obj, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const DEFAULT_TIMEOUT_S: u64 = 120;
const DEFAULT_MAX_TURNS: usize = 8;
const MAX_SUBAGENT_PIPE_BYTES: usize = 4 * 1024 * 1024;

pub fn current_subagent_depth() -> usize {
    std::env::var("PERIDOT_SUBAGENT_DEPTH")
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0)
}

#[derive(Debug, Clone, PartialEq)]
pub enum TaskStatus {
    Pending,
    Running,
    Done(Value),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TaskUsage {
    pub input: u64,
    pub output: u64,
    pub cached_input: u64,
    pub cache_write: u64,
}

impl TaskUsage {
    fn add(&mut self, other: TaskUsage) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cached_input = self.cached_input.saturating_add(other.cached_input);
        self.cache_write = self.cache_write.saturating_add(other.cache_write);
    }

    pub fn to_json(&self) -> Value {
        obj([
            ("input", Value::Int(self.input as i64)),
            ("output", Value::Int(self.output as i64)),
            ("cached_input", Value::Int(self.cached_input as i64)),
            ("cache_write", Value::Int(self.cache_write as i64)),
        ])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskNode {
    pub id: String,
    pub role: String,
    pub prompt: String,
    pub deps: Vec<String>,
    pub timeout_s: u64,
    pub max_turns: usize,
    pub max_tokens: Option<i64>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub base_url: Option<String>,
    pub required_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskGraph {
    pub tasks: Vec<TaskNode>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskOutcome {
    pub id: String,
    pub role: String,
    pub status: TaskStatus,
    pub duration_ms: u64,
    pub attempts: usize,
    pub usage: TaskUsage,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TaskGraphResult {
    pub tasks: Vec<TaskOutcome>,
    pub max_concurrency: usize,
    pub total_ms: u64,
    pub succeeded: usize,
    pub failed: usize,
}

impl TaskGraphResult {
    pub fn has_failures(&self) -> bool {
        self.failed > 0
    }

    pub fn to_json(&self) -> Value {
        let tasks_json: Vec<Value> = self
            .tasks
            .iter()
            .map(|t| {
                let mut m = BTreeMap::new();
                m.insert("id".to_string(), Value::Str(t.id.clone()));
                m.insert("role".to_string(), Value::Str(t.role.clone()));
                m.insert("duration_ms".to_string(), Value::Int(t.duration_ms as i64));
                m.insert("attempts".to_string(), Value::Int(t.attempts as i64));
                m.insert("usage".to_string(), t.usage.to_json());
                match &t.status {
                    TaskStatus::Pending => {
                        m.insert("status".to_string(), Value::Str("pending".into()));
                    }
                    TaskStatus::Running => {
                        m.insert("status".to_string(), Value::Str("running".into()));
                    }
                    TaskStatus::Done(val) => {
                        m.insert("status".to_string(), Value::Str("done".into()));
                        m.insert("output".to_string(), val.clone());
                    }
                    TaskStatus::Failed(err) => {
                        m.insert("status".to_string(), Value::Str("failed".into()));
                        m.insert("error".to_string(), Value::Str(err.clone()));
                    }
                }
                Value::Obj(m)
            })
            .collect();

        obj([
            ("ok", (!self.has_failures()).into()),
            ("max_concurrency", Value::Int(self.max_concurrency as i64)),
            ("total_ms", Value::Int(self.total_ms as i64)),
            ("succeeded", Value::Int(self.succeeded as i64)),
            ("failed", Value::Int(self.failed as i64)),
            ("tasks", Value::Arr(tasks_json)),
        ])
    }
}

fn opt_str_field(v: &Value, key: &str) -> Result<Option<String>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Str(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("field '{key}' must be a string")),
    }
}

fn opt_str_list_field(v: &Value, key: &str) -> Result<Vec<String>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Arr(items)) => {
            let mut out = Vec::with_capacity(items.len());
            for (idx, item) in items.iter().enumerate() {
                let s = item
                    .as_str()
                    .ok_or_else(|| format!("field '{key}[{idx}]' must be a string"))?;
                out.push(s.to_string());
            }
            Ok(out)
        }
        Some(_) => Err(format!("field '{key}' must be an array of strings")),
    }
}

fn opt_pos_i64_field(v: &Value, key: &str) -> Result<Option<i64>, String> {
    match v.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Int(n)) if *n > 0 => Ok(Some(*n)),
        Some(_) => Err(format!("field '{key}' must be a positive integer")),
    }
}

impl TaskGraph {
    /// Parse a `TaskGraph` from a JSON object `{"tasks": [...]}`.
    pub fn from_json(v: &Value) -> Result<Self, String> {
        let arr = v
            .get("tasks")
            .and_then(|x| x.as_arr())
            .ok_or_else(|| "task graph must be an object with a 'tasks' array".to_string())?;
        let mut tasks = Vec::with_capacity(arr.len());
        for (idx, item) in arr.iter().enumerate() {
            if item.as_obj().is_none() {
                return Err(format!("tasks[{idx}] must be a JSON object"));
            }
            let id = item
                .get("id")
                .and_then(|x| x.as_str())
                .ok_or_else(|| format!("tasks[{idx}] missing string 'id'"))?
                .to_string();
            let role = opt_str_field(item, "role")?.unwrap_or_else(|| "worker".to_string());
            let prompt = item
                .get("prompt")
                .and_then(|x| x.as_str())
                .ok_or_else(|| format!("tasks[{idx}] ('{id}') missing string 'prompt'"))?
                .to_string();
            let deps = opt_str_list_field(item, "deps")?;
            let timeout_s = opt_pos_i64_field(item, "timeout_s")?
                .map(|n| n as u64)
                .unwrap_or(DEFAULT_TIMEOUT_S);
            let max_turns = opt_pos_i64_field(item, "max_turns")?
                .and_then(|n| usize::try_from(n).ok())
                .unwrap_or(DEFAULT_MAX_TURNS);
            let max_tokens = opt_pos_i64_field(item, "max_tokens")?;
            let provider = opt_str_field(item, "provider")?;
            let model = opt_str_field(item, "model")?;
            let base_url = opt_str_field(item, "base_url")?;
            let required_keys = opt_str_list_field(item, "required_keys")?;
            tasks.push(TaskNode {
                id,
                role,
                prompt,
                deps,
                timeout_s,
                max_turns,
                max_tokens,
                provider,
                model,
                base_url,
                required_keys,
            });
        }
        Ok(TaskGraph { tasks })
    }
}

/// Validate a `TaskGraph` and return topological execution order using Kahn's algorithm.
pub fn validate_dag(graph: &TaskGraph) -> Result<Vec<String>, String> {
    if graph.tasks.is_empty() {
        return Err("task graph is empty".into());
    }

    let mut id_to_idx: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, t) in graph.tasks.iter().enumerate() {
        if t.id.trim().is_empty() {
            return Err(format!("tasks[{idx}] has an empty id"));
        }
        if id_to_idx.insert(t.id.as_str(), idx).is_some() {
            return Err(format!("duplicate task id '{}'", t.id));
        }
    }

    let n = graph.tasks.len();
    let mut in_degree = vec![0usize; n];
    let mut dependents = vec![Vec::<usize>::new(); n];

    for (idx, t) in graph.tasks.iter().enumerate() {
        let mut seen_deps = BTreeSet::new();
        for dep in &t.deps {
            if dep == &t.id {
                return Err(format!("task '{}' cannot depend on itself", t.id));
            }
            let Some(&dep_idx) = id_to_idx.get(dep.as_str()) else {
                return Err(format!("task '{}' depends on unknown task '{}'", t.id, dep));
            };
            if seen_deps.insert(dep_idx) {
                dependents[dep_idx].push(idx);
                in_degree[idx] += 1;
            }
        }
    }

    let mut queue = VecDeque::new();
    for (idx, &deg) in in_degree.iter().enumerate() {
        if deg == 0 {
            queue.push_back(idx);
        }
    }

    let mut order = Vec::with_capacity(n);
    while let Some(u) = queue.pop_front() {
        order.push(graph.tasks[u].id.clone());
        for &v in &dependents[u] {
            in_degree[v] -= 1;
            if in_degree[v] == 0 {
                queue.push_back(v);
            }
        }
    }

    if order.len() != n {
        let stuck: Vec<&str> = graph
            .tasks
            .iter()
            .enumerate()
            .filter(|(i, _)| in_degree[*i] > 0)
            .map(|(_, t)| t.id.as_str())
            .collect();
        return Err(format!("cycle detected involving tasks: {}", stuck.join(", ")));
    }

    Ok(order)
}

/// Strip at most one markdown code fence (` ```json\n...\n``` ` or ` ```\n...\n``` `).
fn strip_single_fence(text: &str) -> &str {
    let t = text.trim();
    if let Some(after_ticks) = t.strip_prefix("```") {
        if let Some(nl) = after_ticks.find('\n') {
            let lang = after_ticks[..nl].trim_end_matches('\r').trim();
            if lang.is_empty() || lang.eq_ignore_ascii_case("json") {
                let body = &after_ticks[nl + 1..];
                if let Some(inner) = body.strip_suffix("```") {
                    return inner.trim();
                }
            }
        }
    }
    t
}

/// Parse structured JSON output from a child subagent, stripping at most one markdown fence.
pub fn parse_structured_output(text: &str, required_keys: &[String]) -> Result<Value, String> {
    let candidate = strip_single_fence(text);
    match pjson::parse(candidate) {
        Ok(val) => {
            if required_keys.is_empty() {
                return Ok(val);
            }
            let Some(map) = val.as_obj() else {
                return Err("expected a JSON object".into());
            };
            let missing: Vec<&str> = required_keys
                .iter()
                .filter(|k| !map.contains_key(k.as_str()))
                .map(String::as_str)
                .collect();
            if !missing.is_empty() {
                return Err(format!("missing required key(s): {}", missing.join(", ")));
            }
            Ok(val)
        }
        Err(parse_err) => {
            if required_keys.is_empty() {
                Ok(obj([("text", Value::from(text.trim()))]))
            } else {
                Err(format!("invalid JSON output: {parse_err}"))
            }
        }
    }
}

fn resolve_task_provider_kind(
    cfg: &BTreeMap<String, String>,
    provider: Option<&str>,
    default_provider_kind: &str,
) -> String {
    let Some(p) = provider.map(str::trim).filter(|s| !s.is_empty()) else {
        return default_provider_kind.to_string();
    };
    if let Some(kind) = cfg.get(&format!("providers.{p}.kind")) {
        return kind.trim().to_string();
    }
    p.to_string()
}

fn is_local_provider_kind(kind: &str) -> bool {
    engine::is_local_kind(kind) || kind.eq_ignore_ascii_case("local")
}

/// Resolve bounded worker concurrency: explicit > `[agents] max_concurrency` > 1 (local GPU) / 3 (cloud).
pub fn resolve_max_concurrency(
    cfg: &BTreeMap<String, String>,
    explicit: Option<usize>,
    graph: &TaskGraph,
    default_provider_kind: &str,
) -> usize {
    if let Some(n) = explicit {
        return n.max(1);
    }
    if let Some(n) = cfg
        .get("agents.max_concurrency")
        .and_then(|s| s.trim().parse::<usize>().ok())
    {
        return n.max(1);
    }
    let any_local = is_local_provider_kind(default_provider_kind)
        || graph.tasks.iter().any(|t| {
            let k = resolve_task_provider_kind(cfg, t.provider.as_deref(), default_provider_kind);
            is_local_provider_kind(&k)
        });
    if any_local {
        let instances = engine::parse_local_instances(cfg);
        if !instances.is_empty() {
            instances.iter().map(|i| i.parallel_slots).sum::<usize>().max(1)
        } else {
            engine::resolve_parallel_slots(cfg)
        }
    } else {
        3
    }
}

/// Extract `(final_text, error_message, aggregated_usage)` from `peridot exec --json` JSONL stdout.
pub fn parse_exec_jsonl_output(stdout: &str) -> (Option<String>, Option<String>, TaskUsage) {
    let mut final_text = None;
    let mut error_msg = None;
    let mut usage = TaskUsage::default();

    for raw_line in stdout.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(v) = pjson::parse(line) else { continue };
        match v.get("type").and_then(|x| x.as_str()) {
            Some("final") => {
                if let Some(txt) = v.get("text").and_then(|x| x.as_str()) {
                    final_text = Some(txt.to_string());
                }
            }
            Some("usage") => {
                usage.input = usage.input.saturating_add(
                    v.get("input")
                        .and_then(|x| x.as_int())
                        .and_then(|n| u64::try_from(n).ok())
                        .unwrap_or(0),
                );
                usage.output = usage.output.saturating_add(
                    v.get("output")
                        .and_then(|x| x.as_int())
                        .and_then(|n| u64::try_from(n).ok())
                        .unwrap_or(0),
                );
                usage.cache_write = usage.cache_write.saturating_add(
                    v.get("cache_write")
                        .and_then(|x| x.as_int())
                        .and_then(|n| u64::try_from(n).ok())
                        .unwrap_or(0),
                );
                usage.cached_input = usage.cached_input.saturating_add(
                    v.get("cached_input")
                        .and_then(|x| x.as_int())
                        .and_then(|n| u64::try_from(n).ok())
                        .unwrap_or(0),
                );
            }
            Some("error") => {
                if let Some(msg) = v.get("message").and_then(|x| x.as_str()) {
                    error_msg = Some(msg.to_string());
                }
            }
            _ => {}
        }
    }

    (final_text, error_msg, usage)
}

fn build_task_prompt(node: &TaskNode, upstream: &[(&str, Value)]) -> String {
    if upstream.is_empty() {
        return node.prompt.clone();
    }
    let mut map = BTreeMap::new();
    for (dep_id, val) in upstream {
        map.insert((*dep_id).to_string(), val.clone());
    }
    let json_block = pjson::dumps(&Value::Obj(map));
    format!("{}\n\n[upstream_results]\n{}", node.prompt.trim_end(), json_block)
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
                        let avail = MAX_SUBAGENT_PIPE_BYTES.saturating_sub(buf.len());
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

fn run_child_exec(
    node: &TaskNode,
    prompt: &str,
    root: &Path,
    extra_roots: &[PathBuf],
    ponytail: Option<&str>,
    exe: &Path,
    child_depth: &str,
) -> Result<(String, TaskUsage), String> {
    let mut cmd = Command::new(exe);
    cmd.args(["exec", "--json", "--mode", "read-only", "--no-delegate", "--cd"]);
    cmd.arg(root);
    for er in extra_roots {
        cmd.arg("--add-dir").arg(er);
    }
    if let Some(level) = ponytail {
        cmd.args(["--ponytail", level]);
    }
    if let Some(p) = &node.provider {
        cmd.args(["--provider", p]);
    }
    if let Some(m) = &node.model {
        cmd.args(["--model", m]);
    }
    if let Some(u) = &node.base_url {
        cmd.args(["--base-url", u]);
    }
    cmd.args(["--max-turns", &node.max_turns.to_string()]);
    if let Some(mt) = node.max_tokens {
        cmd.args(["--max-tokens", &mt.to_string()]);
    }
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

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn child '{}': {e}", node.id))?;

    let out_t = spawn_pipe_drain(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err_t = spawn_pipe_drain(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));

    if let Some(mut stdin) = child.stdin.take() {
        let bytes = prompt.as_bytes().to_vec();
        std::thread::spawn(move || {
            let _ = stdin.write_all(&bytes);
        });
    }

    let start = Instant::now();
    let timeout = Duration::from_secs(node.timeout_s.max(1));
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(s);
        }
        if start.elapsed() > timeout {
            tools::kill_process_tree(&mut child);
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };

    let stdout_bytes = out_t.join().unwrap_or_default();
    let stderr_bytes = err_t.join().unwrap_or_default();
    let stdout_str = String::from_utf8_lossy(&stdout_bytes);
    let stderr_str = String::from_utf8_lossy(&stderr_bytes);

    let Some(exit_status) = status else {
        return Err(format!("task '{}' timed out after {}s", node.id, node.timeout_s));
    };

    let (final_text, error_msg, usage) = parse_exec_jsonl_output(&stdout_str);
    if !exit_status.success() {
        let detail = error_msg
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                let t = stderr_str.trim();
                (!t.is_empty()).then(|| t.to_string())
            })
            .unwrap_or_else(|| format!("child exited with {exit_status}"));
        return Err(detail);
    }

    let text = final_text.ok_or_else(|| {
        error_msg.unwrap_or_else(|| "child exited 0 without emitting a 'final' event".into())
    })?;
    Ok((text, usage))
}

fn run_single_task(
    node: &TaskNode,
    base_prompt: &str,
    root: &Path,
    extra_roots: &[PathBuf],
    ponytail: Option<&str>,
    exe: &Path,
    child_depth: &str,
) -> TaskOutcome {
    let start = Instant::now();
    let mut total_usage = TaskUsage::default();
    let mut attempts = 0usize;
    let mut prompt = base_prompt.to_string();

    let status = loop {
        attempts += 1;
        match run_child_exec(node, &prompt, root, extra_roots, ponytail, exe, child_depth) {
            Err(err) => break TaskStatus::Failed(err),
            Ok((text, usage)) => {
                total_usage.add(usage);
                match parse_structured_output(&text, &node.required_keys) {
                    Ok(val) => break TaskStatus::Done(val),
                    Err(parse_err) if attempts == 1 => {
                        prompt = format!(
                            "{base_prompt}\n\n[retry_note]\nYour previous response failed structured output validation: {parse_err}\nReturn valid JSON matching the required keys."
                        );
                    }
                    Err(parse_err) => {
                        break TaskStatus::Failed(format!(
                            "structured output validation failed after retry: {parse_err}"
                        ));
                    }
                }
            }
        }
    };

    TaskOutcome {
        id: node.id.clone(),
        role: node.role.clone(),
        status,
        duration_ms: start.elapsed().as_millis() as u64,
        attempts,
        usage: total_usage,
    }
}

/// Execute a validated `TaskGraph` using bounded worker concurrency.
pub fn run_graph(
    graph: &TaskGraph,
    root: &Path,
    cfg: &BTreeMap<String, String>,
    max_concurrency: usize,
    exe_override: Option<&Path>,
) -> Result<TaskGraphResult, String> {
    let parent_depth = current_subagent_depth();
    if parent_depth >= 1 {
        return Err("subagent recursion depth exceeded (max depth 1)".into());
    }
    let _order = validate_dag(graph)?;
    let max_workers = max_concurrency.max(1);
    let exe = match exe_override {
        Some(p) => p.to_path_buf(),
        None => std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?,
    };
    let child_depth = (parent_depth + 1).to_string();
    let extra_roots = crate::configured_extra_dirs(cfg);
    let ponytail_owned = cfg.get("ponytail.level").cloned();

    let n = graph.tasks.len();
    let mut id_to_idx: BTreeMap<&str, usize> = BTreeMap::new();
    for (idx, t) in graph.tasks.iter().enumerate() {
        id_to_idx.insert(t.id.as_str(), idx);
    }

    let mut dep_indices = vec![Vec::<usize>::new(); n];
    let mut dependents = vec![Vec::<usize>::new(); n];
    for (idx, t) in graph.tasks.iter().enumerate() {
        let mut seen = BTreeSet::new();
        for dep in &t.deps {
            let dep_idx = id_to_idx[dep.as_str()];
            if seen.insert(dep_idx) {
                dep_indices[idx].push(dep_idx);
                dependents[dep_idx].push(idx);
            }
        }
    }

    let mut statuses = vec![TaskStatus::Pending; n];
    let mut outcomes: Vec<Option<TaskOutcome>> = vec![None; n];
    let total_start = Instant::now();

    std::thread::scope(|s| {
        let (tx, rx) = mpsc::channel::<(usize, TaskOutcome)>();
        let mut active = 0usize;

        loop {
            while active < max_workers {
                let next_idx = (0..n).find(|&i| {
                    matches!(statuses[i], TaskStatus::Pending)
                        && dep_indices[i]
                            .iter()
                            .all(|&d| matches!(statuses[d], TaskStatus::Done(_)))
                });
                let Some(i) = next_idx else { break };
                statuses[i] = TaskStatus::Running;
                active += 1;

                let node = &graph.tasks[i];
                let upstream: Vec<(&str, Value)> = dep_indices[i]
                    .iter()
                    .filter_map(|&d| match &statuses[d] {
                        TaskStatus::Done(v) => Some((graph.tasks[d].id.as_str(), v.clone())),
                        _ => None,
                    })
                    .collect();
                let prompt = build_task_prompt(node, &upstream);
                let tx_i = tx.clone();
                let exe_ref = exe.as_path();
                let depth_ref = child_depth.as_str();
                let extra_ref = extra_roots.as_slice();
                let pt_ref = ponytail_owned.as_deref();
                s.spawn(move || {
                    let outcome = run_single_task(node, &prompt, root, extra_ref, pt_ref, exe_ref, depth_ref);
                    let _ = tx_i.send((i, outcome));
                });
            }

            if active == 0 {
                break;
            }

            let Ok((idx, outcome)) = rx.recv() else { break };
            active -= 1;
            statuses[idx] = outcome.status.clone();
            outcomes[idx] = Some(outcome);

            if matches!(statuses[idx], TaskStatus::Failed(_)) {
                let failed_id = &graph.tasks[idx].id;
                let mut queue = VecDeque::new();
                queue.push_back(idx);
                while let Some(u) = queue.pop_front() {
                    for &v in &dependents[u] {
                        if matches!(statuses[v], TaskStatus::Pending) {
                            let msg = format!("blocked by failed dependency '{failed_id}'");
                            statuses[v] = TaskStatus::Failed(msg.clone());
                            outcomes[v] = Some(TaskOutcome {
                                id: graph.tasks[v].id.clone(),
                                role: graph.tasks[v].role.clone(),
                                status: TaskStatus::Failed(msg),
                                duration_ms: 0,
                                attempts: 0,
                                usage: TaskUsage::default(),
                            });
                            queue.push_back(v);
                        }
                    }
                }
            }
        }
    });

    let final_outcomes: Vec<TaskOutcome> = outcomes
        .into_iter()
        .enumerate()
        .map(|(i, o)| {
            o.unwrap_or_else(|| TaskOutcome {
                id: graph.tasks[i].id.clone(),
                role: graph.tasks[i].role.clone(),
                status: TaskStatus::Failed("task did not execute".into()),
                duration_ms: 0,
                attempts: 0,
                usage: TaskUsage::default(),
            })
        })
        .collect();

    let succeeded = final_outcomes
        .iter()
        .filter(|o| matches!(o.status, TaskStatus::Done(_)))
        .count();
    let failed = final_outcomes.len().saturating_sub(succeeded);

    Ok(TaskGraphResult {
        tasks: final_outcomes,
        max_concurrency: max_workers,
        total_ms: total_start.elapsed().as_millis() as u64,
        succeeded,
        failed,
    })
}

/// Run a child subagent inside an isolated detached git worktree under `scratch`,
/// returning `{final, diff, worktree_cleaned: true}` without mutating `root`.
pub fn run_worktree_subagent(
    root: &Path,
    prompt: &str,
    cfg: &BTreeMap<String, String>,
    scratch: &Path,
    exe_override: Option<&Path>,
) -> Result<Value, String> {
    if current_subagent_depth() >= 1 {
        return Err("subagent recursion depth exceeded (max depth 1)".into());
    }
    let exe = match exe_override {
        Some(p) => p.to_path_buf(),
        None => std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?,
    };
    let wt_id = agent::session::mint_id();
    let wt_path = scratch.join(format!("subagent-wt-{wt_id}"));
    let guard = crate::arena::WorktreeGuard::create(root, &wt_path)?;

    let mut cmd = Command::new(&exe);
    cmd.args(["exec", "--json", "--mode", "workspace-write", "--no-delegate", "--cd"]);
    cmd.arg(guard.path());
    if let Some(level) = cfg.get("ponytail.level") {
        cmd.args(["--ponytail", level]);
    }
    if let Some(mt) = cfg.get("subagents.max_turns") {
        cmd.args(["--max-turns", mt]);
    }
    cmd.arg("-");
    cmd.env("PERIDOT_SUBAGENT_DEPTH", "1");
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn worktree subagent: {e}"))?;
    let out_t = spawn_pipe_drain(child.stdout.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    let err_t = spawn_pipe_drain(child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>));
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let timeout_s = cfg
        .get("subagents.timeout_s")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(180)
        .max(1);
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break Some(s);
        }
        if start.elapsed() > Duration::from_secs(timeout_s) {
            tools::kill_process_tree(&mut child);
            break None;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let stdout_bytes = out_t.join().unwrap_or_default();
    let stderr_bytes = err_t.join().unwrap_or_default();
    let Some(exit_status) = status else {
        return Err(format!("worktree subagent timed out after {timeout_s}s"));
    };
    let stdout_str = String::from_utf8_lossy(&stdout_bytes);
    let stderr_str = String::from_utf8_lossy(&stderr_bytes);
    let (final_text, err_msg, _usage) = parse_exec_jsonl_output(&stdout_str);
    if !exit_status.success() {
        return Err(err_msg
            .or_else(|| {
                let t = stderr_str.trim();
                (!t.is_empty()).then(|| t.to_string())
            })
            .unwrap_or_else(|| format!("worktree subagent exited with {exit_status}")));
    }

    let wt_s = tools::show(guard.path());
    let diff_out = Command::new("git")
        .args(["-C", &wt_s, "diff", "HEAD"])
        .output()
        .map_err(|e| format!("git diff failed: {e}"))?;
    let diff = String::from_utf8_lossy(&diff_out.stdout).to_string();
    drop(guard);

    Ok(obj([
        ("final", final_text.unwrap_or_default().into()),
        ("diff", diff.into()),
        ("worktree_cleaned", true.into()),
    ]))
}

pub fn format_summary(res: &TaskGraphResult) -> String {
    let mut lines = vec![format!(
        "run: {}/{} succeeded, {} failed (max_concurrency={}, {}ms)",
        res.succeeded,
        res.tasks.len(),
        res.failed,
        res.max_concurrency,
        res.total_ms
    )];
    for t in &res.tasks {
        match &t.status {
            TaskStatus::Done(_) => lines.push(format!(
                "  [ok]   {} ({}) attempts={} {}ms tokens={}+{}",
                t.id, t.role, t.attempts, t.duration_ms, t.usage.input, t.usage.output
            )),
            TaskStatus::Failed(err) => lines.push(format!(
                "  [fail] {} ({}) attempts={} {}ms — {}",
                t.id, t.role, t.attempts, t.duration_ms, err
            )),
            TaskStatus::Pending | TaskStatus::Running => lines.push(format!(
                "  [wait] {} ({})",
                t.id, t.role
            )),
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, deps: &[&str]) -> TaskNode {
        TaskNode {
            id: id.into(),
            role: "researcher".into(),
            prompt: format!("do {id}"),
            deps: deps.iter().map(|s| (*s).into()).collect(),
            timeout_s: 30,
            max_turns: 4,
            max_tokens: None,
            provider: None,
            model: None,
            base_url: None,
            required_keys: Vec::new(),
        }
    }

    #[test]
    fn validate_dag_accepts_diamond_and_rejects_invalid_graphs() {
        let diamond = TaskGraph {
            tasks: vec![
                node("root", &[]),
                node("left", &["root"]),
                node("right", &["root"]),
                node("join", &["left", "right"]),
            ],
        };
        let order = validate_dag(&diamond).unwrap();
        assert_eq!(order[0], "root");
        assert_eq!(order[3], "join");

        // Empty graph
        assert!(validate_dag(&TaskGraph { tasks: vec![] }).is_err());

        // Empty id
        let empty_id = TaskGraph { tasks: vec![node(" ", &[])] };
        assert!(validate_dag(&empty_id).is_err());

        // Duplicate id
        let dup = TaskGraph { tasks: vec![node("a", &[]), node("a", &[])] };
        assert!(validate_dag(&dup).unwrap_err().contains("duplicate"));

        // Missing dep
        let missing = TaskGraph { tasks: vec![node("a", &["ghost"])] };
        assert!(validate_dag(&missing).unwrap_err().contains("unknown"));

        // Self dep
        let self_dep = TaskGraph { tasks: vec![node("a", &["a"])] };
        assert!(validate_dag(&self_dep).unwrap_err().contains("itself"));

        // Cycle
        let cycle = TaskGraph {
            tasks: vec![node("a", &["b"]), node("b", &["c"]), node("c", &["a"])],
        };
        assert!(validate_dag(&cycle).unwrap_err().contains("cycle"));
    }

    #[test]
    fn parse_structured_output_fences_and_required_keys() {
        let req = vec!["summary".to_string(), "files".to_string()];

        // Single ```json ... ``` fence with LF
        let fenced = "```json\n{\"summary\": \"ok\", \"files\": [\"a.rs\"]}\n```";
        let v = parse_structured_output(fenced, &req).unwrap();
        assert_eq!(v.get("summary").and_then(|x| x.as_str()), Some("ok"));

        // Single ``` ... ``` fence with CRLF
        let crlf = "```\r\n{\"summary\": \"win\", \"files\": []}\r\n```";
        let v2 = parse_structured_output(crlf, &req).unwrap();
        assert_eq!(v2.get("summary").and_then(|x| x.as_str()), Some("win"));

        // Missing required key
        let missing = "{\"summary\": \"only\"}";
        let err = parse_structured_output(missing, &req).unwrap_err();
        assert!(err.contains("files"), "{err}");

        // Double-fenced must be rejected when required_keys is non-empty
        let double_fenced = "```json\n```json\n{\"summary\": \"ok\", \"files\": []}\n```\n```";
        assert!(parse_structured_output(double_fenced, &req).is_err());

        // Plain prose rejected when required_keys non-empty, wrapped when empty
        assert!(parse_structured_output("just prose", &req).is_err());
        let wrapped = parse_structured_output("just prose", &[]).unwrap();
        assert_eq!(wrapped.get("text").and_then(|x| x.as_str()), Some("just prose"));
    }

    #[test]
    fn resolve_max_concurrency_defaults_and_overrides() {
        let cloud_graph = TaskGraph {
            tasks: vec![node("a", &[]), node("b", &[])],
        };
        let empty_cfg = BTreeMap::new();
        assert_eq!(resolve_max_concurrency(&empty_cfg, None, &cloud_graph, "anthropic"), 3);
        assert_eq!(resolve_max_concurrency(&empty_cfg, None, &cloud_graph, "llama-server"), 1);

        // Local task inside cloud-default graph forces 1
        let mut mixed_graph = cloud_graph.clone();
        mixed_graph.tasks[1].provider = Some("strata-poly".into());
        assert_eq!(resolve_max_concurrency(&empty_cfg, None, &mixed_graph, "openai"), 1);

        // Config [agents] max_concurrency overrides default
        let mut cfg = BTreeMap::new();
        cfg.insert("agents.max_concurrency".into(), "4".into());
        assert_eq!(resolve_max_concurrency(&cfg, None, &mixed_graph, "llama-server"), 4);

        // Explicit flag overrides config and clamps >= 1
        assert_eq!(resolve_max_concurrency(&cfg, Some(2), &cloud_graph, "anthropic"), 2);
        assert_eq!(resolve_max_concurrency(&cfg, Some(0), &cloud_graph, "anthropic"), 1);
    }

    #[test]
    fn depth_guard_refuses_nested_run_graph() {
        let _guard = crate::home::env_lock();
        let prev = std::env::var("PERIDOT_SUBAGENT_DEPTH").ok();
        std::env::set_var("PERIDOT_SUBAGENT_DEPTH", "1");

        let g = TaskGraph { tasks: vec![node("a", &[])] };
        let res = run_graph(&g, Path::new("."), &BTreeMap::new(), 1, None);
        assert!(res.unwrap_err().contains("subagent recursion depth exceeded"));

        if let Some(v) = prev {
            std::env::set_var("PERIDOT_SUBAGENT_DEPTH", v);
        } else {
            std::env::remove_var("PERIDOT_SUBAGENT_DEPTH");
        }
    }

    #[test]
    fn orchestrator_subagent_worktree_returns_diff_without_mutating_parent() {
        let base = tools::test_scratch_dir("wt_subagent");
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        let scratch = base.join("scratch");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&scratch).unwrap();

        let repo_s = tools::show(&repo);
        let run_git = |args: &[&str]| {
            let out = Command::new("git").args(["-C", &repo_s]).args(args).output().unwrap();
            assert!(out.status.success(), "git {:?} failed: {}", args, String::from_utf8_lossy(&out.stderr));
        };
        run_git(&["init"]);
        run_git(&["config", "user.email", "t@example.com"]);
        run_git(&["config", "user.name", "t"]);
        std::fs::write(repo.join("hello.txt"), "one\n").unwrap();
        run_git(&["add", "."]);
        run_git(&["commit", "-m", "init"]);

        let stub = base.join("stub_worker.py");
        std::fs::write(
            &stub,
            r#"import sys, json, pathlib
args = sys.argv[1:]
cd = args[args.index('--cd') + 1]
p = pathlib.Path(cd) / 'hello.txt'
p.write_text('two\n', encoding='utf-8')
print(json.dumps({'type': 'final', 'text': 'updated'}))
"#,
        )
        .unwrap();
        let wrapper = if cfg!(windows) {
            let w = base.join("stub_worker.cmd");
            std::fs::write(&w, format!("@python \"{}\" %*\r\n", stub.display())).unwrap();
            w
        } else {
            let w = base.join("stub_worker.sh");
            std::fs::write(&w, format!("#!/bin/sh\npython3 \"{}\" \"$@\"\n", stub.display())).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = std::fs::metadata(&w).unwrap().permissions();
                perms.set_mode(0o755);
                let _ = std::fs::set_permissions(&w, perms);
            }
            w
        };

        let val = run_worktree_subagent(&repo, "change hello", &BTreeMap::new(), &scratch, Some(&wrapper)).unwrap();
        assert_eq!(val.get("final").and_then(|v| v.as_str()), Some("updated"));
        assert!(val.get("diff").and_then(|v| v.as_str()).unwrap_or("").contains("-one"));
        assert!(val.get("diff").and_then(|v| v.as_str()).unwrap_or("").contains("+two"));
        assert_eq!(std::fs::read_to_string(repo.join("hello.txt")).unwrap(), "one\n", "parent repo must remain untouched");

        let _ = std::fs::remove_dir_all(&base);
    }
}
