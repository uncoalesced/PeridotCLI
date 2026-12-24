//! Built-in tools (read, write, edit, bash, grep) and permission modes.
//!
//! Modes:
//! - `read-only`: read and grep inside the workspace; everything else denied or asked.
//! - `workspace-write`: adds write/edit inside the workspace; bash needs approval.
//! - `yolo`: everything allowed, anywhere.
//! An "ask" goes to `Ctx::approve`; headless `exec` answers no.

use pjson::{obj, Value};
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub mod checkpoint;
pub mod debt;
pub mod hooks;
pub mod mcp;
pub mod media;
pub mod rea;
pub mod sha256;
pub mod watchdog;
pub mod win_job;
pub mod wire;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    ReadOnly,
    WorkspaceWrite,
    Yolo,
}

impl std::str::FromStr for Mode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s {
            "read-only" => Ok(Mode::ReadOnly),
            "workspace-write" => Ok(Mode::WorkspaceWrite),
            "yolo" => Ok(Mode::Yolo),
            _ => Err(format!("unknown mode '{s}' (read-only, workspace-write, yolo)")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    Plan,
    Manual,
    AcceptEdits,
    Auto,
}

impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionMode::Plan => "plan",
            PermissionMode::Manual => "manual",
            PermissionMode::AcceptEdits => "accept-edits",
            PermissionMode::Auto => "auto",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            PermissionMode::Plan => "Explores and presents a plan; blocks edits and shell writes",
            PermissionMode::Manual => "Asks before edits and most commands",
            PermissionMode::AcceptEdits => "Edits workspace files without asking; commands follow /access",
            PermissionMode::Auto => "Auto-approves workspace edits; commands follow /access",
        }
    }

    pub fn cycle_next(self) -> Self {
        match self {
            PermissionMode::Auto => PermissionMode::Manual,
            PermissionMode::Manual => PermissionMode::AcceptEdits,
            PermissionMode::AcceptEdits => PermissionMode::Plan,
            PermissionMode::Plan => PermissionMode::Auto,
        }
    }
}

impl std::str::FromStr for PermissionMode {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "plan" => Ok(PermissionMode::Plan),
            "manual" => Ok(PermissionMode::Manual),
            "accept-edits" | "accept_edits" | "acceptedits" => Ok(PermissionMode::AcceptEdits),
            "auto" => Ok(PermissionMode::Auto),
            other => Err(format!("unknown permissions '{other}' (use: plan | manual | accept-edits | auto)")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessLevel {
    Strict,
    Auto,
    Full,
}

impl AccessLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            AccessLevel::Strict => "strict",
            AccessLevel::Auto => "auto",
            AccessLevel::Full => "full",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            AccessLevel::Strict => "Ask before every file write and shell command",
            AccessLevel::Auto => "Auto-allow safe read-only commands (ls, git status); ask for others",
            AccessLevel::Full => "Unrestricted local shell and filesystem access",
        }
    }
}

impl std::str::FromStr for AccessLevel {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "strict" | "request-review" => Ok(AccessLevel::Strict),
            "auto" => Ok(AccessLevel::Auto),
            "full" | "turbo" => Ok(AccessLevel::Full),
            other => Err(format!("unknown access '{other}' (use: strict | auto | full)")),
        }
    }
}

/// Returns true only for single, unchained read-only inspection commands.
pub fn is_safe_readonly_command(cmd: &str) -> bool {
    let t = cmd.trim();
    if t.is_empty() {
        return false;
    }
    if t.chars().any(|c| matches!(c, ';' | '&' | '|' | '>' | '<' | '`' | '\n' | '\r')) || t.contains("$(") {
        return false;
    }
    let parts: Vec<&str> = t.split_whitespace().collect();
    let Some(first_raw) = parts.first() else {
        return false;
    };
    let bin = Path::new(first_raw)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(first_raw)
        .to_ascii_lowercase();
    let bin = bin.strip_suffix(".exe").unwrap_or(&bin);
    match bin {
        // No `tree`: `tree -o <file>` writes anywhere.
        "ls" | "dir" | "pwd" | "whoami" | "uname" | "wc" | "stat" | "file" | "which" | "where" => true,
        "git" => {
            let sub = parts.get(1).copied().unwrap_or("");
            let allowed_sub = matches!(sub, "status" | "diff" | "log" | "show" | "rev-parse" | "branch");
            // Outside a repo, or with --no-index, `git diff a b` reads any two files on disk.
            let outside_path = |p: &str| {
                p.starts_with(['/', '\\', '~'])
                    || p == ".."
                    || p.contains("../")
                    || p.contains("..\\")
                    || p.as_bytes().get(1) == Some(&b':')
            };
            let unsafe_flag = parts[1..].iter().any(|p| {
                *p == "--output"
                    || p.starts_with("--output=")
                    || *p == "--ext-diff"
                    || *p == "--no-index"
                    || outside_path(p)
                    || *p == "-c"
                    || p.starts_with("-c")
                    || matches!(
                        *p,
                        "-d"
                            | "-D"
                            | "--delete"
                            | "-m"
                            | "-M"
                            | "--move"
                            | "-f"
                            | "--force"
                            | "--set-upstream-to"
                            | "--unset-upstream"
                            | "--edit-description"
                    )
                    || p.starts_with("--set-upstream-to=")
            });
            allowed_sub && !unsafe_flag
        }
        "rustc" => matches!(parts.get(1).copied(), Some("--version")),
        _ => false,
    }
}

#[derive(Debug, PartialEq)]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DecisionOutcome {
    Allow,
    AskYes,
    AskNo,
    Deny,
}

impl DecisionOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            DecisionOutcome::Allow => "allow",
            DecisionOutcome::AskYes => "ask_yes",
            DecisionOutcome::AskNo => "ask_no",
            DecisionOutcome::Deny => "deny",
        }
    }
}

/// Orthogonal `/permissions` + `/access` decision engine (stricter policy wins).
pub fn decide_combined(
    perm: PermissionMode,
    access: AccessLevel,
    tool: &str,
    inside: bool,
    bash_cmd: Option<&str>,
) -> Decision {
    use Decision::*;
    if tool.starts_with("mcp__")
        || matches!(
            tool,
            "media_generate_image"
                | "media_edit_image"
                | "media_generate_video"
                | "media_job_status"
                | "media_list_models"
        )
    {
        return if perm == PermissionMode::Plan {
            Deny
        } else {
            Ask
        };
    }
    if perm == PermissionMode::Auto && access == AccessLevel::Full {
        return Allow;
    }
    if matches!(tool, "plan" | "recall" | "local_model" | "delegate" | "session_search" | "discover_tools" | "subagent") {
        return Allow;
    }
    if matches!(tool, "wire_search" | "wire_read" | "wire_cite" | "wire_run" | "wire_feed") {
        return if perm == PermissionMode::Manual || access == AccessLevel::Strict {
            Ask
        } else {
            Allow
        };
    }
    if matches!(tool, "read" | "grep" | "ls" | "find" | "inspect_binary") {
        if inside {
            return Allow;
        }
        return if access == AccessLevel::Full && perm != PermissionMode::Plan {
            Allow
        } else {
            Ask
        };
    }
    if perm == PermissionMode::Plan {
        return Deny;
    }
    match tool {
        "write" | "edit" | "memory_write" => {
            if !inside && access != AccessLevel::Full {
                Deny
            } else if access == AccessLevel::Strict || perm == PermissionMode::Manual {
                Ask
            } else {
                Allow
            }
        }
        "persona_memory" | "skill_manage" => {
            if access == AccessLevel::Strict || perm == PermissionMode::Manual {
                Ask
            } else if access == AccessLevel::Full {
                Allow
            } else {
                Ask
            }
        }
        "bash" => match access {
            AccessLevel::Strict => Ask,
            AccessLevel::Full => {
                if perm == PermissionMode::Manual {
                    Ask
                } else {
                    Allow
                }
            }
            AccessLevel::Auto => {
                if perm != PermissionMode::Manual && bash_cmd.is_some_and(is_safe_readonly_command) {
                    Allow
                } else {
                    Ask
                }
            }
        },
        _ => Deny,
    }
}

pub const MAX_WORKSPACES: usize = 32;

pub struct Ctx {
    /// Primary canonical workspace root.
    pub root: PathBuf,
    /// All attached canonical workspace roots (supports up to `MAX_WORKSPACES`, >= 16).
    pub roots: Vec<PathBuf>,
    pub mode: Mode,
    pub permission_mode: PermissionMode,
    pub access_level: AccessLevel,
    /// Where full bash output goes when it is truncated.
    pub scratch: PathBuf,
    pub approve: Box<dyn Fn(&str) -> bool>,
    /// The model's current plan, (step, status), set by the `plan` tool.
    pub plan: RefCell<Vec<(String, String)>>,
    /// Env vars removed from every bash command: `SECRET_VARS` plus custom provider keys.
    pub secret_vars: Vec<String>,
    /// `[tools] protect_secrets`: key files (.env, *.pem, id_rsa, ...) need approval and grep skips them.
    pub protect_secrets: bool,
    /// Optional handler for `recall` and `memory_write` tools when `[memory] enabled = true`.
    pub memory_handler: Option<Box<dyn Fn(&str, &Value) -> Result<String, String>>>,
    /// Optional handler for `local_model` delegation (cloud orchestrator -> local GPU model).
    pub local_model_handler: Option<Box<dyn Fn(&str, Option<&str>) -> Result<String, String>>>,
    /// Optional handler for `delegate(role, prompt, system?)` role-based model routing.
    pub delegate_handler: Option<Box<dyn Fn(&str, &str, Option<&str>) -> Result<String, String>>>,
    /// Require interactive approval before agent mutates global persona memory or skills.
    pub learning_write_approval: bool,
    /// Optional handler for `persona_memory`, `skill_manage`, and `session_search` tools.
    pub learning_handler: Option<Box<dyn Fn(&str, &Value) -> Result<String, String>>>,
    /// Optional reversible file checkpoint store for `write` and `edit` tools.
    pub checkpoint: Option<Rc<checkpoint::CheckpointStore>>,
    /// Optional hook invoked on every permission check with `(tool, what, outcome)`.
    pub decision_hook: Option<Box<dyn Fn(&str, &str, DecisionOutcome)>>,
    /// Policy overrides for discovered MCP tools (`mcp__<server>__<tool>`).
    pub mcp_policies: BTreeMap<String, mcp::McpToolPolicy>,
    /// Optional handler for `mcp__*` tools.
    pub mcp_handler: Option<Box<dyn Fn(&str, &Value) -> Result<String, String>>>,
    /// Optional handler for orchestrator `subagent` tool (`read-only` or isolated `worktree`).
    pub subagent_handler: Option<Box<dyn Fn(&Value) -> Result<String, String>>>,
    /// Optional handler for progressive `discover_tools` search when > 12 MCP tools exist.
    pub discover_tools_handler: Option<Box<dyn Fn(&str) -> Result<String, String>>>,
    /// Optional handler for opt-in `media_generate_image` / `media_generate_video` tools.
    pub media_handler: Option<Box<dyn Fn(&str, &Value) -> Result<String, String>>>,
    /// Optional handler for native Agent Wire tools (`wire_search`, `wire_read`, `wire_cite`, `wire_run`).
    pub wire_handler: Option<Box<dyn Fn(&str, &Value) -> Result<String, String>>>,
    /// Configured lifecycle hooks (`PreToolUse`, `PostToolUse`, `Stop`).
    pub hooks: Vec<hooks::HookSpec>,
    /// Exit code of the latest `bash` tool execution (cleared at the start of `tools::run`).
    pub last_bash_exit_code: RefCell<Option<i32>>,
}

/// Reject any existing ancestor/target symlink or Windows reparse point that resolves outside `roots`.
pub fn reject_reparse_escape(roots: &[PathBuf], target: &Path) -> Result<(), String> {
    let mut cur = PathBuf::new();
    for comp in target.components() {
        cur.push(comp);
        let Ok(meta) = fs::symlink_metadata(&cur) else {
            continue;
        };
        #[cfg(windows)]
        let is_reparse = {
            use std::os::windows::fs::MetadataExt;
            const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
            meta.file_type().is_symlink() || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
        };
        #[cfg(not(windows))]
        let is_reparse = meta.file_type().is_symlink();
        if is_reparse {
            let canon = fs::canonicalize(&cur)
                .map_err(|_| format!("{}: reparse/link target missing; refusing", show(&cur)))?;
            if !roots.iter().any(|r| canon.starts_with(r)) {
                return Err(format!(
                    "{}: symlink/junction escapes workspace roots (-> {})",
                    show(&cur),
                    show(&canon)
                ));
            }
        }
    }
    Ok(())
}

/// Fallback unique matcher when exact `old_text` has 0 hits: matches line-by-line ignoring trailing whitespace.
/// Returns `Ok(Some((byte_start, byte_end)))` strictly when exactly 1 match exists.
fn find_unique_trimmed_match(text: &str, old: &str) -> Result<Option<(usize, usize)>, String> {
    let old_lines: Vec<&str> = old.lines().collect();
    if old_lines.is_empty() {
        return Ok(None);
    }
    let mut line_spans: Vec<(usize, usize, &str)> = Vec::new();
    let mut offset = 0usize;
    for chunk in text.split_inclusive('\n') {
        let content = chunk.trim_end_matches(['\r', '\n']);
        line_spans.push((offset, offset + chunk.len(), content));
        offset += chunk.len();
    }
    if offset < text.len() {
        let content = text[offset..].trim_end_matches(['\r', '\n']);
        line_spans.push((offset, text.len(), content));
    }
    if old_lines.len() > line_spans.len() {
        return Ok(None);
    }
    let mut hits = Vec::new();
    let max_i = line_spans.len() - old_lines.len();
    for i in 0..=max_i {
        let matched = old_lines
            .iter()
            .enumerate()
            .all(|(j, want)| line_spans[i + j].2.trim_end() == want.trim_end());
        if matched {
            let start = line_spans[i].0;
            let mut end = line_spans[i + old_lines.len() - 1].1;
            if !old.ends_with('\n') {
                end = line_spans[i + old_lines.len() - 1].0 + line_spans[i + old_lines.len() - 1].2.len();
            }
            hits.push((start, end));
            if hits.len() > 1 {
                return Err("old_text matches multiple locations ignoring trailing whitespace; add context".into());
            }
        }
    }
    Ok(hits.into_iter().next())
}

    /// File names that usually hold keys or passwords. Templates like `.env.example` are not secret.
pub fn resolve_normalized(p: &Path) -> Result<PathBuf, String> {
    let mut norm = PathBuf::new();
    for c in p.components() {
        match c {
            Component::ParentDir => {
                norm.pop();
            }
            Component::CurDir => {}
            other => norm.push(other),
        }
    }
    let mut existing = norm;
    let mut rest = Vec::new();
    // symlink_metadata, not exists(): a dangling link must count as existing, then fail below.
    while fs::symlink_metadata(&existing).is_err() {
        match existing.file_name() {
            Some(n) => rest.push(n.to_owned()),
            None => break,
        }
        if !existing.pop() {
            break;
        }
    }
    let mut out = match fs::canonicalize(&existing) {
        Ok(c) => c,
        Err(_) if fs::symlink_metadata(&existing).is_ok() => {
            return Err(format!("{}: link target is missing; refusing to follow it", show(&existing)))
        }
        Err(_) => existing,
    };
    for n in rest.iter().rev() {
        out.push(n);
    }
    Ok(out)
}

/// True for paths inside a `.git` folder. Git runs commands named in `.git/config`
/// (`core.fsmonitor`, `diff.external`) and `.git/hooks`, so a free write there is a free shell.
pub fn is_git_internal(p: &Path) -> bool {
    p.components().any(|c| match c {
        Component::Normal(s) => s
            .to_str()
            .map(|n| n.split(':').next().unwrap_or("").trim_end_matches(['.', ' ']).eq_ignore_ascii_case(".git"))
            .unwrap_or(false),
        _ => false,
    })
}

pub fn is_secret_file(p: &Path) -> bool {
    let Some(name) = p.file_name().and_then(|n| n.to_str()) else { return false };
    // Windows opens `x.pem::$DATA` and `x.pem.` as `x.pem`: drop the stream part and trailing dots/spaces.
    let n = name.split(':').next().unwrap_or("").trim_end_matches(['.', ' ']).to_ascii_lowercase();
    if n.ends_with(".env") {
        return true;
    }
    if n.starts_with(".env") {
        return !matches!(n.as_str(), ".env.example" | ".env.sample" | ".env.template");
    }
    matches!(n.as_str(), ".netrc" | "_netrc" | ".npmrc" | ".pypirc" | "credentials" | "credentials.json" | ".git-credentials")
        || n.starts_with("id_rsa")
        || n.starts_with("id_ed25519")
        || n.starts_with("id_ecdsa")
        || [".pem", ".key", ".pfx", ".p12", ".keystore", ".jks"].iter().any(|e| n.ends_with(e))
}

impl Ctx {
    pub fn new(root: &Path, mode: Mode, scratch: PathBuf, approve: Box<dyn Fn(&str) -> bool>) -> Result<Self, String> {
        let root = fs::canonicalize(root).map_err(|e| format!("workspace {}: {e}", root.display()))?;
        let secret_vars = SECRET_VARS.iter().map(|s| s.to_string()).collect();
        let (permission_mode, access_level) = match mode {
            Mode::ReadOnly => (PermissionMode::Plan, AccessLevel::Strict),
            Mode::WorkspaceWrite => (PermissionMode::AcceptEdits, AccessLevel::Auto),
            Mode::Yolo => (PermissionMode::Auto, AccessLevel::Full),
        };
        Ok(Ctx {
            roots: vec![root.clone()],
            root,
            mode,
            permission_mode,
            access_level,
            scratch,
            approve,
            plan: RefCell::new(Vec::new()),
            secret_vars,
            protect_secrets: true,
            memory_handler: None,
            local_model_handler: None,
            delegate_handler: None,
            learning_write_approval: true,
            learning_handler: None,
            checkpoint: None,
            decision_hook: None,
            mcp_policies: BTreeMap::new(),
            mcp_handler: None,
            subagent_handler: None,
            discover_tools_handler: None,
            media_handler: None,
            wire_handler: None,
            hooks: Vec::new(),
            last_bash_exit_code: RefCell::new(None),
        })
    }

    /// Absolute, normalised path; the existing part is canonicalised so `..` and links can't escape.
    /// A link whose target is missing is refused: a write would follow it to wherever it points.
    pub fn resolve(&self, p: &str) -> Result<PathBuf, String> {
        let joined = if Path::new(p).is_absolute() { PathBuf::from(p) } else { self.root.join(p) };
        resolve_normalized(&joined)
    }

    /// Resolve a path for read-only lookup. If `p` is relative and missing under primary `self.root`,
    /// probe attached `self.roots[1..]` and return an unambiguous match (or error if > 1 match).
    pub fn resolve_for_read(&self, p: &str) -> Result<PathBuf, String> {
        let primary = self.resolve(p)?;
        if Path::new(p).is_absolute() || p == "." || fs::symlink_metadata(&primary).is_ok() {
            return Ok(primary);
        }
        let mut hits = Vec::new();
        for extra in self.roots.iter().skip(1) {
            let candidate = resolve_normalized(&extra.join(p))?;
            if fs::symlink_metadata(&candidate).is_ok() {
                hits.push(candidate);
            }
        }
        match hits.as_slice() {
            [one] => Ok(one.clone()),
            [] => Ok(primary),
            many => Err(format!(
                "ambiguous relative path '{p}' matches multiple attached workspaces: {}",
                many.iter().map(|m| show(m)).collect::<Vec<_>>().join(", ")
            )),
        }
    }

    pub fn add_root(&mut self, dir: &Path) -> Result<PathBuf, String> {
        let canon = fs::canonicalize(dir).map_err(|e| format!("workspace {}: {e}", dir.display()))?;
        if !canon.is_dir() {
            return Err(format!("workspace {} is not a directory", show(&canon)));
        }
        if self.roots.iter().any(|r| r == &canon) {
            return Ok(canon);
        }
        if self.roots.len() >= MAX_WORKSPACES {
            return Err(format!("workspace limit reached (max {MAX_WORKSPACES} folders)"));
        }
        self.roots.push(canon.clone());
        Ok(canon)
    }

    pub fn set_policies(&mut self, perm: PermissionMode, access: AccessLevel) {
        self.permission_mode = perm;
        self.access_level = access;
        self.mode = match (perm, access) {
            (PermissionMode::Auto, AccessLevel::Full) => Mode::Yolo,
            (PermissionMode::Plan, _) => Mode::ReadOnly,
            _ => Mode::WorkspaceWrite,
        };
    }

    pub fn is_inside(&self, path: &Path) -> bool {
        path.starts_with(&self.root) || self.roots.iter().any(|r| path.starts_with(r))
    }

    fn check(&self, tool: &str, path: &Path, what: &str) -> Result<(), String> {
        self.check_cmd(tool, path, what, None)
    }

    /// Authorizes an unconfigured verification bash command using the active permission policy.
    pub fn authorize_bash(&self, cmd: &str) -> Result<(), String> {
        self.check_cmd("bash", &self.root, &format!("verify: {cmd}"), Some(cmd))
    }

    fn check_cmd(&self, tool: &str, path: &Path, what: &str, bash_cmd: Option<&str>) -> Result<(), String> {
        let mut d = decide_combined(
            self.permission_mode,
            self.access_level,
            tool,
            self.is_inside(path),
            bash_cmd,
        );
        if tool.starts_with("mcp__") {
            let policy = self.mcp_policies.get(tool).copied().unwrap_or_default();
            d = if self.permission_mode == PermissionMode::Plan {
                if !policy.read_only {
                    Decision::Deny
                } else if policy.auto_allow {
                    Decision::Allow
                } else {
                    Decision::Ask
                }
            } else if policy.auto_allow && self.permission_mode != PermissionMode::Manual {
                Decision::Allow
            } else {
                Decision::Ask
            };
        }
        if !self.learning_write_approval && d == Decision::Ask && matches!(tool, "persona_memory" | "skill_manage") {
            d = Decision::Allow;
        }
        // Key files never go to the model without a yes, even inside the workspace.
        let full_yolo = self.permission_mode == PermissionMode::Auto && self.access_level == AccessLevel::Full;
        if self.protect_secrets && d == Decision::Allow && !full_yolo && is_secret_file(path) {
            d = Decision::Ask;
        }
        // Writes into .git would let the model turn an auto-allowed `git status` into any command.
        if d == Decision::Allow && !full_yolo && matches!(tool, "write" | "edit") && is_git_internal(path) {
            d = Decision::Ask;
        }
        // Without its own .git, git takes model-written HEAD/config/objects at the root as a
        // bare repo (core.worktree + core.fsmonitor), which no `.git` path rule can see.
        let runs_git = bash_cmd
            .and_then(|c| c.split_whitespace().next())
            .and_then(|b| Path::new(b).file_stem()?.to_str())
            .is_some_and(|b| b.eq_ignore_ascii_case("git"));
        if d == Decision::Allow && !full_yolo && tool == "bash" && runs_git && !path.join(".git").exists() {
            d = Decision::Ask;
        }
        let outcome = match d {
            Decision::Allow => DecisionOutcome::Allow,
            Decision::Ask => {
                if (self.approve)(what) {
                    DecisionOutcome::AskYes
                } else {
                    DecisionOutcome::AskNo
                }
            }
            Decision::Deny => DecisionOutcome::Deny,
        };
        if let Some(ref hook) = self.decision_hook {
            hook(tool, what, outcome);
        }
        let ok = matches!(outcome, DecisionOutcome::Allow | DecisionOutcome::AskYes);
        if ok {
            Ok(())
        } else {
            Err(format!(
                "denied by permissions ({}/{}) for {what}",
                self.permission_mode.as_str(),
                self.access_level.as_str()
            ))
        }
    }
}

pub fn show(p: &Path) -> String {
    let s = p.display().to_string();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
}

/// Portable scratch root for unit tests (honors `PERIDOT_TEST_SCRATCH`, keeps C:\ clean on Windows).
pub fn test_scratch_dir(sub: &str) -> PathBuf {
    if let Ok(v) = std::env::var("PERIDOT_TEST_SCRATCH") {
        let t = v.trim();
        if !t.is_empty() {
            return PathBuf::from(t).join(sub);
        }
    }
    #[cfg(windows)]
    {
        let e_drive = Path::new(r"E:\");
        if e_drive.is_dir() {
            return PathBuf::from(r"E:\Peridot-scratch\pcli-tests").join(sub);
        }
    }
    std::env::temp_dir().join("peridot-cli-tests").join(sub)
}

#[cfg(windows)]
fn replace_file_windows(src: &Path, dst: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    const MOVEFILE_REPLACE_EXISTING: u32 = 0x1;
    extern "system" {
        fn MoveFileExW(existing: *const u16, new: *const u16, flags: u32) -> i32;
    }
    let src_w: Vec<u16> = src.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let dst_w: Vec<u16> = dst.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let ok = unsafe { MoveFileExW(src_w.as_ptr(), dst_w.as_ptr(), MOVEFILE_REPLACE_EXISTING) };
    if ok != 0 {
        Ok(())
    } else {
        Err(format!("MoveFileExW failed: {}", std::io::Error::last_os_error()))
    }
}

/// Write bytes atomically via a temp file in the destination directory and OS atomic replace.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::time::{SystemTime, UNIX_EPOCH};
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() && !parent.exists() {
            fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", show(parent)))?;
        }
    }
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let tmp_path = path.with_file_name(format!("{file_name}.tmp.{pid}.{nanos}"));
    // The swap gives the file the temp file's mode: carry the old one over (Unix exec bit),
    // and refuse a read-only target the way a plain write would.
    // shortcut: explicit Windows ACLs on the old file are not copied (inherited ones are); use ReplaceFileW if that matters.
    let old_perms = fs::metadata(path).ok().map(|m| m.permissions());
    if old_perms.as_ref().is_some_and(|p| p.readonly()) {
        return Err(format!("{}: file is read-only", show(path)));
    }
    fs::write(&tmp_path, bytes).map_err(|e| format!("{}: {e}", show(&tmp_path)))?;
    if let Some(perms) = old_perms {
        if let Err(e) = fs::set_permissions(&tmp_path, perms) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("{}: {e}", show(&tmp_path)));
        }
    }
    #[cfg(windows)]
    {
        if let Err(e) = replace_file_windows(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(e);
        }
    }
    #[cfg(not(windows))]
    {
        if let Err(e) = fs::rename(&tmp_path, path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("{}: {e}", show(path)));
        }
    }
    Ok(())
}

fn schema(props: &[(&str, &str, &str)], required: &[&str]) -> Value {
    let p = props
        .iter()
        .map(|(n, t, d)| (n.to_string(), obj([("type", (*t).into()), ("description", (*d).into())])))
        .collect();
    obj([
        ("type", "object".into()),
        ("properties", Value::Obj(p)),
        ("required", Value::Arr(required.iter().map(|r| (*r).into()).collect())),
    ])
}

/// (name, description, JSON Schema) for every tool.
pub fn specs() -> Vec<(&'static str, &'static str, Value)> {
    vec![
        ("read", "Read a text file. Returns numbered lines.",
            schema(&[("path", "string", "File path, relative to the workspace or absolute"), ("offset", "integer", "First line, 1-based"), ("limit", "integer", "Max lines (default 2000)")], &["path"])),
        ("write", "Create or overwrite a file with the given content.",
            schema(&[("path", "string", "File path"), ("content", "string", "Full file content")], &["path", "content"])),
        ("edit", "Replace one exact, unique occurrence of old_text with new_text in a file.",
            schema(&[("path", "string", "File path"), ("old_text", "string", "Exact text to replace; must occur once"), ("new_text", "string", "Replacement")], &["path", "old_text", "new_text"])),
        ("bash", "Run a shell command (sh on Linux/macOS/Termux, cmd.exe on Windows) in the workspace.",
            schema(&[("command", "string", "Command line"), ("timeout_s", "integer", "Timeout in seconds (default 120)"), ("idle_timeout_s", "integer", "Kill after this many seconds with no output (default 300, 0 = off). Output redirected to a file counts as none: use 0 for long silent commands")], &["command"])),
        ("grep", "Find lines containing a literal string in a file or folder (recursive).",
            schema(&[("pattern", "string", "Literal text to find"), ("path", "string", "File or folder (default: workspace)")], &["pattern"])),
        ("ls", "List one folder: names (folders end in /) and file sizes.",
            schema(&[("path", "string", "Folder (default: workspace)")], &[])),
        ("find", "Find files by glob. * and ? stay within one folder name, ** crosses folders. A pattern without / matches file names anywhere.",
            schema(&[("pattern", "string", "Glob, e.g. *.rs or src/**/mod.rs"), ("path", "string", "Folder to search (default: workspace)")], &["pattern"])),
        ("plan", "Replace your task plan. Keep exactly one step in_progress while working.",
            obj([
                ("type", "object".into()),
                ("properties", obj([("items", obj([
                    ("type", "array".into()),
                    ("description", "Steps in order".into()),
                    ("items", schema(&[("step", "string", "Short step"), ("status", "string", "pending | in_progress | completed")], &["step", "status"])),
                ]))])),
                ("required", Value::Arr(vec!["items".into()])),
            ])),
        ("recall", "Recall scoped, budgeted, freshness-checked project memory.",
            schema(&[
                ("path", "string", "Optional file or folder path to seed ranking"),
                ("topic", "string", "Optional topic keyword"),
                ("query", "string", "Optional natural-language or symbol query"),
                ("section", "string", "Optional .pmd section name"),
                ("budget", "integer", "Optional token budget cap"),
            ], &[])),
        ("memory_write", "Write a verified project memory module (.pmd) with file:line pointers.",
            schema(&[
                ("id", "string", "Module id ([a-zA-Z0-9_-]{1,64})"),
                ("topic", "string", "Short module topic"),
                ("covers", "string", "Comma-separated covered paths"),
                ("content", "string", "Full .pmd text with ## sections and file:line pointers"),
            ], &["id", "topic", "content"])),
        ("local_model", "Delegate a self-contained subtask (summarization, extraction, boilerplate, quick check) to the local GPU model.",
            schema(&[
                ("prompt", "string", "Self-contained prompt and context for the local model"),
                ("system", "string", "Optional system instruction for the local model"),
            ], &["prompt"])),
        ("delegate", "Delegate a self-contained subtask to a configured model role (planner, coder, reviewer, summarizer, or local).",
            schema(&[
                ("role", "string", "Configured role name (e.g. planner, coder, reviewer, summarizer, or local)"),
                ("prompt", "string", "Self-contained prompt and context for the delegated model"),
                ("system", "string", "Optional system instruction for the delegated model"),
            ], &["role", "prompt"])),
        ("persona_memory", "Add, patch, or remove durable cross-project facts in MIND.md or USER.md (declarative facts only, never imperative rules).",
            schema(&[
                ("action", "string", "add | patch | remove"),
                ("target", "string", "mind | user"),
                ("content", "string", "New declarative fact text (required for add/patch; optional [domain=X conf=0.85] prefix)"),
                ("old_text", "string", "Unique substring identifying the entry to patch/remove"),
            ], &["action", "target"])),
        ("skill_manage", "Create, patch, attach reference files to, or remove a reusable skill in ~/.prdt/skills/.",
            schema(&[
                ("action", "string", "create | patch | write_file | remove"),
                ("name", "string", "Lowercase-hyphenated skill name"),
                ("content", "string", "Full SKILL.md (create), replacement text (patch), or file content (write_file)"),
                ("old_text", "string", "Exact unique text to replace when action=patch"),
                ("file_path", "string", "Relative path under references/, templates/, or scripts/ when action=write_file"),
            ], &["action", "name"])),
        ("session_search", "Search past local JSONL session transcripts in ~/.prdt/sessions/ offline.",
            schema(&[
                ("query", "string", "Keywords to search across previous conversations"),
                ("limit", "integer", "Max matching sessions to return (default 5)"),
            ], &["query"])),
        ("inspect_binary", "Inspect ELF/PE/Mach-O/GGUF/Safetensors/ZIP/ASAR headers within a bounded 64 KiB window.",
            schema(&[("path", "string", "Path to binary or artifact")], &["path"])),
        ("discover_tools", "Search extended MCP tools when more than 12 external tools are connected.",
            schema(&[("query", "string", "Keywords matching tool name or description")], &["query"])),
        ("subagent", "Run an isolated read-only or detached git-worktree child agent subtask.",
            schema(&[
                ("prompt", "string", "Self-contained task brief for the child agent"),
                ("mode", "string", "read-only | worktree (default read-only)"),
            ], &["prompt"])),
        ("media_generate_image", "Local sd-server image generation (default ON; turn off via [media] allow_diffusion = false).",
            schema(&[
                ("prompt", "string", "Image prompt"),
                ("size", "string", "Image dimensions e.g. 512x512"),
                ("out_path", "string", "Output file path inside workspace"),
                ("async", "boolean", "Use native async /sdcpp/v1/img_gen endpoint"),
            ], &["prompt", "out_path"])),
        ("media_edit_image", "Edit an image via sd-server (/v1/images/edits).",
            schema(&[
                ("prompt", "string", "Edit instruction"),
                ("image", "string", "Source image path or base64 data URI"),
                ("out_path", "string", "Output file path inside workspace"),
            ], &["prompt", "out_path"])),
        ("media_generate_video", "Local sd-server async video generation (Wan2.1/2.2, MiniMax-H3, LTX-2.3/2.5, HunyuanVideo 1.5, LingBot-Video).",
            schema(&[
                ("prompt", "string", "Video generation prompt"),
                ("video_frames", "integer", "Number of frames (default 33)"),
                ("fps", "integer", "Frames per second (default 16)"),
            ], &["prompt"])),
        ("media_job_status", "Poll or cancel an async sd-server image/video job.",
            schema(&[
                ("job_id", "string", "Job identifier from img_gen or vid_gen"),
                ("cancel", "boolean", "Request job cancellation"),
            ], &["job_id"])),
        ("media_list_models", "List sd-server recipes, model files, and capabilities.",
            schema(&[], &[])),
        ("wire_search", "Search live web, Hacker News, Reddit (with archive fallback), and Wikipedia via native Agent Wire.",
            schema(&[
                ("query", "string", "Search query"),
                ("limit", "integer", "Max results (default 6)"),
            ], &["query"])),
        ("wire_read", "Fetch and clean a web URL or Reddit thread into spotlight-wrapped, BM25-sliced Markdown.",
            schema(&[
                ("url", "string", "HTTP/HTTPS public URL"),
                ("query", "string", "Optional focus query for BM25 slicing"),
                ("max_tokens", "integer", "Approximate token budget"),
            ], &["url"])),
        ("wire_cite", "Anonymously verify URLs cited in text and count [[UNSOURCED]] markers.",
            schema(&[("text", "string", "Draft answer text containing URLs")], &["text"])),
        ("wire_feed", "Fetch a live feed from reddit (sub[:hot|top|new]), hn (front|new|best), github (owner/repo releases), arxiv, or rss URL.",
            schema(&[
                ("platform", "string", "One of: reddit, hn, github, arxiv, rss"),
                ("target", "string", "Subreddit[:sort], HN mode, owner/repo, arXiv query, or RSS URL"),
                ("limit", "integer", "Max items (default 8, max 30)"),
            ], &["platform", "target"])),
        ("wire_run", "Execute a multi-step native Agent Wire pipeline (search/feed/read/cite) keeping raw pages out of context.",
            obj([
                ("type", "object".into()),
                ("properties", obj([("steps", obj([("type", "array".into()), ("description", "List of {op, ...} steps".into())]))])),
                ("required", Value::Arr(vec!["steps".into()])),
            ])),
    ]
}

/// Tools that `[tools] extra = false` turns off.
pub const EXTRA_TOOLS: [&str; 3] = ["ls", "find", "plan"];

/// Glob match on '/'-separated paths: `*`, `?` stay in one segment, `**` spans segments.
/// ASCII case-insensitive (Windows file names).
pub fn glob_match(pat: &str, path: &str) -> bool {
    let p = pat.as_bytes();
    let s = path.as_bytes();
    let stride = s.len() + 1;
    let mut memo = vec![0u8; (p.len() + 1) * stride];

    fn m(p: &[u8], s: &[u8], pi: usize, si: usize, stride: usize, memo: &mut [u8]) -> bool {
        let key = pi * stride + si;
        match memo[key] {
            1 => return false,
            2 => return true,
            _ => {}
        }
        let ans = match p.get(pi) {
            None => si == s.len(),
            Some(b'*') if p.get(pi + 1) == Some(&b'*') => {
                if p.get(pi + 2) == Some(&b'/') {
                    let next_p = pi + 3;
                    m(p, s, next_p, si, stride, memo)
                        || (si..s.len()).any(|i| s[i] == b'/' && m(p, s, next_p, i + 1, stride, memo))
                } else {
                    let next_p = pi + 2;
                    (si..=s.len()).any(|i| m(p, s, next_p, i, stride, memo))
                }
            }
            Some(b'*') => {
                let mut hit = false;
                for i in si..=s.len() {
                    if m(p, s, pi + 1, i, stride, memo) {
                        hit = true;
                        break;
                    }
                    if i < s.len() && s[i] == b'/' {
                        break;
                    }
                }
                hit
            }
            Some(b'?') => si < s.len() && s[si] != b'/' && m(p, s, pi + 1, si + 1, stride, memo),
            Some(c) => si < s.len() && s[si].eq_ignore_ascii_case(c) && m(p, s, pi + 1, si + 1, stride, memo),
        };
        memo[key] = if ans { 2 } else { 1 };
        ans
    }

    m(p, s, 0, 0, stride, &mut memo)
}

const MAX_LIST: usize = 500;

/// Sorted children of `dir` for recursive walks. Symlinks and junctions are left out:
/// following them would leave the workspace without a permission check, or loop.
fn walk_entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| !t.is_symlink())).map(|e| e.path()).collect();
    v.sort();
    v
}

fn find(base: &Path, dir: &Path, pat: &str, by_name: bool, hits: &mut Vec<String>) {
    for e in walk_entries(dir) {
        if hits.len() > MAX_LIST {
            return;
        }
        let name = e.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if matches!(name, ".git" | "target" | "node_modules") {
            continue;
        }
        let rel = e.strip_prefix(base).map(show).unwrap_or_default().replace('\\', "/");
        if glob_match(pat, if by_name { name } else { &rel }) {
            hits.push(if e.is_dir() { format!("{rel}/") } else { rel });
        }
        if e.is_dir() {
            find(base, &e, pat, by_name, hits);
        }
    }
}

fn arg<'a>(a: &'a Value, k: &str) -> Result<&'a str, String> {
    a.get(k).and_then(|v| v.as_str()).ok_or_else(|| format!("missing string argument '{k}'"))
}

fn int_arg(a: &Value, k: &str, default: i64) -> i64 {
    a.get(k).and_then(|v| v.as_int()).unwrap_or(default)
}

/// Run one tool. `Err` text goes back to the model as an error result.
pub fn run(ctx: &Ctx, name: &str, args: &Value) -> Result<String, String> {
    *ctx.last_bash_exit_code.borrow_mut() = None;
    if args.as_obj().is_none() {
        return Err("arguments must be a JSON object".into());
    }
    match name {
        "recall" | "memory_write" => {
            ctx.check(name, &ctx.root, name)?;
            match &ctx.memory_handler {
                Some(h) => h(name, args),
                None => Err("project memory is disabled ([memory] enabled = false)".into()),
            }
        }
        "local_model" => {
            ctx.check(name, &ctx.root, name)?;
            let prompt = arg(args, "prompt")?;
            let system = args.get("system").and_then(|v| v.as_str());
            if let Some(h) = &ctx.local_model_handler {
                h(prompt, system)
            } else if let Some(h) = &ctx.delegate_handler {
                h("local", prompt, system)
            } else {
                Err("local_model delegation is unavailable (no local engine configured)".into())
            }
        }
        "delegate" => {
            let role = arg(args, "role")?;
            ctx.check(name, &ctx.root, &format!("delegate({role})"))?;
            let prompt = arg(args, "prompt")?;
            let system = args.get("system").and_then(|v| v.as_str());
            match &ctx.delegate_handler {
                Some(h) => h(role, prompt, system),
                None => Err("delegate delegation is unavailable (no role router configured)".into()),
            }
        }
        "persona_memory" | "skill_manage" | "session_search" => {
            let action = args.get("action").and_then(|v| v.as_str()).unwrap_or("");
            let target = args.get("target").or_else(|| args.get("name")).and_then(|v| v.as_str()).unwrap_or("");
            let summary = if action.is_empty() { name.to_string() } else { format!("{name} {action} {target}").trim().to_string() };
            ctx.check(name, &ctx.root, &summary)?;
            match &ctx.learning_handler {
                Some(h) => h(name, args),
                None => Err(format!("{name} handler is not active in this mode")),
            }
        }
        "read" => {
            let p = ctx.resolve_for_read(arg(args, "path")?)?;
            ctx.check("read", &p, &format!("read {}", show(&p)))?;
            let offset = int_arg(args, "offset", 1).max(1) as usize;
            let limit = int_arg(args, "limit", 2000).clamp(1, 2000) as usize;
            // Line by line: a multi-GB log costs only the lines shown, not the whole file.
            let f = fs::File::open(&p).map_err(|e| format!("{}: {e}", show(&p)))?;
            let mut out = Vec::new();
            for (i, line) in std::io::BufRead::lines(std::io::BufReader::new(f)).enumerate().skip(offset - 1).take(limit) {
                out.push(format!("{}\t{}", i + 1, line.map_err(|e| format!("{}: {e}", show(&p)))?));
            }
            Ok(if out.is_empty() { "(empty)".into() } else { out.join("\n") })
        }
        "write" => {
            let p = ctx.resolve(arg(args, "path")?)?;
            reject_reparse_escape(&ctx.roots, &p)?;
            let content = arg(args, "content")?;
            ctx.check("write", &p, &format!("write {}", show(&p)))?;
            let pre = match &ctx.checkpoint {
                Some(cp) => Some(cp.capture_pre(&p, ctx.protect_secrets)?),
                None => None,
            };
            // Temp file + swap: an interrupted write never leaves the old file empty.
            write_atomic(&p, content.as_bytes())?;
            if let (Some(cp), Some(pre)) = (&ctx.checkpoint, pre) {
                cp.record_post(pre, "write", content.as_bytes())?;
            }
            Ok(format!("wrote {} bytes to {}", content.len(), show(&p)))
        }
        "edit" => {
            let p = ctx.resolve(arg(args, "path")?)?;
            reject_reparse_escape(&ctx.roots, &p)?;
            let (old, new) = (arg(args, "old_text")?, arg(args, "new_text")?);
            ctx.check("edit", &p, &format!("edit {}", show(&p)))?;
            if old.is_empty() {
                return Err("old_text is empty".into());
            }
            let text = fs::read_to_string(&p).map_err(|e| format!("{}: {e}", show(&p)))?;
            match text.matches(old).count() {
                1 => {
                    let pre = match &ctx.checkpoint {
                        Some(cp) => Some(cp.capture_pre(&p, ctx.protect_secrets)?),
                        None => None,
                    };
                    let updated = text.replacen(old, new, 1);
                    write_atomic(&p, updated.as_bytes())?;
                    if let (Some(cp), Some(pre)) = (&ctx.checkpoint, pre) {
                        cp.record_post(pre, "edit", updated.as_bytes())?;
                    }
                    Ok(format!("edited {}", show(&p)))
                }
                0 => match find_unique_trimmed_match(&text, old)? {
                    Some((start, end)) => {
                        let pre = match &ctx.checkpoint {
                            Some(cp) => Some(cp.capture_pre(&p, ctx.protect_secrets)?),
                            None => None,
                        };
                        let mut updated = String::with_capacity(text.len() + new.len());
                        updated.push_str(&text[..start]);
                        updated.push_str(new);
                        updated.push_str(&text[end..]);
                        write_atomic(&p, updated.as_bytes())?;
                        if let (Some(cp), Some(pre)) = (&ctx.checkpoint, pre) {
                            cp.record_post(pre, "edit", updated.as_bytes())?;
                        }
                        Ok(format!("edited {} (trailing-whitespace match)", show(&p)))
                    }
                    None => Err(format!("old_text not found in {}", show(&p))),
                },
                n => Err(format!("old_text occurs {n} times in {}; add context to make it unique", show(&p))),
            }
        }
        "bash" => {
            let cmd = arg(args, "command")?;
            ctx.check_cmd("bash", &ctx.root, &format!("run: {cmd}"), Some(cmd))?;
            let total = int_arg(args, "timeout_s", 120).clamp(1, 3600) as u64;
            let idle = int_arg(args, "idle_timeout_s", 300).clamp(0, 3600) as u64;
            bash(ctx, cmd, total, idle)
        }
        "grep" => {
            let pat = arg(args, "pattern")?;
            let p = ctx.resolve_for_read(args.get("path").and_then(|v| v.as_str()).unwrap_or("."))?;
            ctx.check("grep", &p, &format!("grep {}", show(&p)))?;
            if pat.is_empty() {
                return Err("pattern is empty".into());
            }
            let mut hits = Vec::new();
            grep(&ctx.root, &p, pat, ctx.protect_secrets && ctx.mode != Mode::Yolo, &mut hits);
            Ok(if hits.is_empty() { "no matches".into() } else { hits.join("\n") })
        }
        "ls" => {
            let p = ctx.resolve_for_read(args.get("path").and_then(|v| v.as_str()).unwrap_or("."))?;
            ctx.check("ls", &p, &format!("ls {}", show(&p)))?;
            let rd = fs::read_dir(&p).map_err(|e| format!("{}: {e}", show(&p)))?;
            let mut rows: Vec<String> = rd
                .flatten()
                .map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    match e.metadata() {
                        Ok(m) if m.is_dir() => format!("{name}/"),
                        Ok(m) => format!("{name}\t{}", m.len()),
                        Err(_) => name,
                    }
                })
                .collect();
            rows.sort();
            let n = rows.len();
            rows.truncate(MAX_LIST);
            if n > MAX_LIST {
                rows.push(format!("({} more not shown)", n - MAX_LIST));
            }
            Ok(if rows.is_empty() { "(empty folder)".into() } else { rows.join("\n") })
        }
        "find" => {
            let pat = arg(args, "pattern")?.replace('\\', "/");
            let p = ctx.resolve_for_read(args.get("path").and_then(|v| v.as_str()).unwrap_or("."))?;
            ctx.check("find", &p, &format!("find {}", show(&p)))?;
            if pat.is_empty() || pat.len() > 200 {
                return Err("pattern must be 1-200 characters".into());
            }
            let mut hits = Vec::new();
            find(&p, &p, &pat, !pat.contains('/'), &mut hits);
            if hits.len() > MAX_LIST {
                hits.truncate(MAX_LIST);
                hits.push(format!("(stopped at {MAX_LIST} matches)"));
            }
            Ok(if hits.is_empty() { "no matches".into() } else { hits.join("\n") })
        }
        "plan" => {
            let items = args.get("items").and_then(|v| v.as_arr()).ok_or("missing array argument 'items'")?;
            let mut plan = Vec::new();
            for it in items {
                let step = arg(it, "step")?.to_string();
                let status = arg(it, "status")?.to_string();
                if !matches!(status.as_str(), "pending" | "in_progress" | "completed") {
                    return Err(format!("bad status '{status}' (pending, in_progress, completed)"));
                }
                plan.push((step, status));
            }
            let text = plan
                .iter()
                .map(|(s, st)| format!("{} {s}", match st.as_str() { "completed" => "[x]", "in_progress" => "[>]", _ => "[ ]" }))
                .collect::<Vec<_>>()
                .join("\n");
            *ctx.plan.borrow_mut() = plan;
            Ok(if text.is_empty() { "(plan cleared)".into() } else { text })
        }
        "inspect_binary" => {
            let p = ctx.resolve_for_read(arg(args, "path")?)?;
            ctx.check("inspect_binary", &p, &format!("inspect_binary {}", show(&p)))?;
            let val = rea::inspect_binary(&p)?;
            Ok(pjson::dumps(&val))
        }
        "discover_tools" => {
            let q = args.get("query").and_then(|v| v.as_str()).unwrap_or("");
            ctx.check("discover_tools", &ctx.root, "discover_tools")?;
            match &ctx.discover_tools_handler {
                Some(h) => h(q),
                None => Ok("[]".into()),
            }
        }
        "subagent" => {
            let mode = args.get("mode").and_then(|v| v.as_str()).unwrap_or("read-only");
            if mode == "worktree" && ctx.permission_mode == PermissionMode::Plan {
                return Err("denied: subagent mode 'worktree' is blocked in plan mode".into());
            }
            ctx.check("subagent", &ctx.root, &format!("subagent mode={mode}"))?;
            match &ctx.subagent_handler {
                Some(h) => h(args),
                None => Err("subagent handler is not active in this mode".into()),
            }
        }
        "media_generate_image"
        | "media_edit_image"
        | "media_generate_video"
        | "media_job_status"
        | "media_list_models" => {
            ctx.check(name, &ctx.root, &format!("{name} (local diffusion)"))?;
            match &ctx.media_handler {
                Some(h) => h(name, args),
                None => Err("diffusion generation is turned off in config ([media] allow_diffusion = false)".into()),
            }
        }
        "wire_search" | "wire_read" | "wire_cite" | "wire_run" | "wire_feed" => {
            ctx.check(name, &ctx.root, name)?;
            match &ctx.wire_handler {
                Some(h) => h(name, args),
                None => Err("Agent Wire is disabled (enable in `peridot onboarding` or [wire] enabled = true)".into()),
            }
        }
        name if name.starts_with("mcp__") => {
            ctx.check(name, &ctx.root, &format!("mcp tool {name}"))?;
            match &ctx.mcp_handler {
                Some(h) => h(name, args),
                None => Err(format!("MCP tool '{name}' is not configured")),
            }
        }
        other => Err(format!("unknown tool '{other}'")),
    }
}

const MAX_OUT: usize = 30_000;
/// Removed from the environment of every bash command.
pub const SECRET_VARS: [&str; 5] = ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY", "NVIDIA_API_KEY", "NIM_API_KEY"];
const MAX_HITS: usize = 200;

fn grep(root: &Path, p: &Path, pat: &str, skip_secrets: bool, hits: &mut Vec<String>) {
    if hits.len() >= MAX_HITS {
        return;
    }
    if p.is_dir() {
        for e in walk_entries(p) {
            let skip = matches!(e.file_name().and_then(|n| n.to_str()), Some(".git" | "target" | "node_modules")) || (skip_secrets && is_secret_file(&e));
            if !skip {
                grep(root, &e, pat, skip_secrets, hits);
            }
        }
    } else if let Ok(text) = fs::read_to_string(p) {
        let rel = p.strip_prefix(root).map(show).unwrap_or_else(|_| show(p));
        for (i, line) in text.lines().enumerate() {
            if line.contains(pat) {
                hits.push(format!("{rel}:{}: {}", i + 1, line.chars().take(300).collect::<String>()));
                if hits.len() >= MAX_HITS {
                    hits.push(format!("(stopped at {MAX_HITS} matches)"));
                    return;
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BashOutput {
    pub exit_code: Option<i32>,
    pub timed_out: bool,
    /// Set with `timed_out` when the kill was for silence, not total time.
    pub idle: bool,
    pub output: String,
    pub full_output_path: Option<PathBuf>,
    pub duration_ms: u64,
}

static BASH_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Kill `child` and any descendant processes in its tree/process group, then wait for exit.
pub fn kill_process_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    let _ = Command::new("taskkill")
        .args(["/T", "/F", "/PID", &child.id().to_string()])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    #[cfg(unix)]
    unsafe {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        let _ = kill(-(child.id() as i32), 9);
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Execute a shell command in `ctx.root` with secret scrubbing and timeout tree-kill.
pub fn bash_exec(ctx: &Ctx, cmd: &str, timeout_s: u64) -> Result<BashOutput, String> {
    bash_exec_idle(ctx, cmd, timeout_s, 0)
}

/// `bash_exec` that also kills a command after `idle_s` seconds without output (0 = off).
pub fn bash_exec_idle(ctx: &Ctx, cmd: &str, timeout_s: u64, idle_s: u64) -> Result<BashOutput, String> {
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        c.arg("/C").raw_arg(cmd); // raw: cmd.exe does its own parsing
        c
    };
    #[cfg(not(windows))]
    let mut c = {
        use std::os::unix::process::CommandExt;
        let mut c = Command::new("sh");
        c.arg("-c").arg(cmd);
        c.process_group(0);
        c
    };
    // Commands the model runs must never see the cloud keys.
    for var in &ctx.secret_vars {
        c.env_remove(var);
    }
    let start = Instant::now();
    let mut child = c
        .current_dir(&ctx.root)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn failed: {e}"))?;
    let idle = (idle_s > 0).then(|| Duration::from_secs(idle_s));
    let run = watchdog::wait(&mut child, Duration::from_secs(timeout_s), idle)?;
    let duration_ms = start.elapsed().as_millis() as u64;
    let mut output = String::from_utf8_lossy(&run.stdout).into_owned();
    let err = String::from_utf8_lossy(&run.stderr).into_owned();
    if !err.is_empty() {
        output.push_str(if output.is_empty() { "" } else { "\n" });
        output.push_str(&err);
    }
    if run.held {
        output.push_str(if output.is_empty() { "" } else { "\n" });
        output.push_str("[a background process still holds the output; later output is not shown]");
    }
    let (exit_code, timed_out, idle) = match run.stop {
        watchdog::Stop::Exited(s) => (s.code(), false, false),
        watchdog::Stop::TimedOut => (None, true, false),
        watchdog::Stop::Idle => (None, true, true),
    };
    let full_output_path = if output.chars().count() > MAX_OUT {
        let _ = fs::create_dir_all(&ctx.scratch);
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let pid = std::process::id();
        let seq = BASH_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let f = ctx.scratch.join(format!("bash-{millis}-{pid}-{seq}.txt"));
        if fs::write(&f, &output).is_ok() {
            Some(f)
        } else {
            None
        }
    } else {
        None
    };
    Ok(BashOutput {
        exit_code,
        timed_out,
        idle,
        output,
        full_output_path,
        duration_ms,
    })
}

fn bash(ctx: &Ctx, cmd: &str, timeout_s: u64, idle_s: u64) -> Result<String, String> {
    let res = bash_exec_idle(ctx, cmd, timeout_s, idle_s)?;
    *ctx.last_bash_exit_code.borrow_mut() = res.exit_code;
    let head = if res.idle {
        format!("killed: no output for {idle_s}s (set idle_timeout_s to 0 if the command is meant to be silent)")
    } else if res.timed_out {
        format!("timed out after {timeout_s}s")
    } else {
        format!(
            "exit code {}",
            res.exit_code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "?".into())
        )
    };
    if res.output.chars().count() > MAX_OUT {
        let chars: Vec<char> = res.output.chars().collect();
        let half = MAX_OUT / 2;
        let cut: String = chars[..half]
            .iter()
            .chain(['\n', '…', '\n'].iter())
            .chain(chars[chars.len() - half..].iter())
            .collect();
        let note = match &res.full_output_path {
            Some(f) => format!("full output: {}", show(f)),
            None => "full output not saved".into(),
        };
        return Ok(format!("{head} (output truncated, {note})\n{cut}"));
    }
    Ok(format!("{head}\n{}", res.output))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = super::test_scratch_dir(name);
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn ctx(name: &str, mode: Mode) -> Ctx {
        let d = scratch(name);
        Ctx::new(&d, mode, d.join(".scratch"), Box::new(|_| false)).unwrap()
    }

    fn a(json: &str) -> Value {
        pjson::parse(json).unwrap()
    }

    #[test]
    fn permission_table() {
        use AccessLevel as A;
        use Decision::*;
        use PermissionMode as P;
        assert_eq!(decide_combined(P::Plan, A::Strict, "read", true, None), Allow);
        assert_eq!(decide_combined(P::Plan, A::Strict, "read", false, None), Ask);
        assert_eq!(decide_combined(P::Plan, A::Auto, "write", true, None), Deny);
        assert_eq!(decide_combined(P::Plan, A::Auto, "bash", true, Some("ls")), Deny);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "edit", true, None), Allow);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "write", false, None), Deny);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("cargo build")), Ask);
        assert_eq!(decide_combined(P::Auto, A::Full, "write", false, None), Allow);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "nope", true, None), Deny);
    }

    #[test]
    fn write_edit_read_grep() {
        let c = ctx("wer", Mode::WorkspaceWrite);
        run(&c, "write", &a(r#"{"path":"sub/a.txt","content":"one\ntwo\ntwo\n"}"#)).unwrap();
        assert!(run(&c, "edit", &a(r#"{"path":"sub/a.txt","old_text":"two","new_text":"2"}"#)).unwrap_err().contains("occurs 2 times"));
        run(&c, "edit", &a(r#"{"path":"sub/a.txt","old_text":"one","new_text":"1"}"#)).unwrap();
        assert_eq!(run(&c, "read", &a(r#"{"path":"sub/a.txt","offset":1,"limit":2}"#)).unwrap(), "1\t1\n2\ttwo");
        let g = run(&c, "grep", &a(r#"{"pattern":"two"}"#)).unwrap();
        assert!(g.contains("a.txt:2: two") && g.contains("a.txt:3: two"), "{g}");
    }

    #[test]
    fn escapes_and_modes_are_denied() {
        let c = ctx("deny", Mode::WorkspaceWrite);
        let e = run(&c, "write", &a(r#"{"path":"../outside.txt","content":"x"}"#)).unwrap_err();
        assert!(e.starts_with("denied"), "{e}");
        assert!(!c.root.parent().unwrap().join("outside.txt").exists());
        // headless approval says no
        assert!(run(&c, "bash", &a(r#"{"command":"echo hi"}"#)).unwrap_err().starts_with("denied"));
        let ro = ctx("ro", Mode::ReadOnly);
        assert!(run(&ro, "write", &a(r#"{"path":"a.txt","content":"x"}"#)).unwrap_err().starts_with("denied"));
        assert!(run(&ro, "read", &a(r#"{"path":"x"}"#)).is_err());
        assert!(run(&ro, "read", &a(r#""not an object""#)).unwrap_err().contains("JSON object"));
    }

    #[test]
    fn glob_rules() {
        assert!(glob_match("*.rs", "main.rs"));
        assert!(glob_match("*.RS", "main.rs"));
        assert!(!glob_match("*.rs", "src/main.rs"));
        assert!(glob_match("src/**/mod.rs", "src/mod.rs"));
        assert!(glob_match("src/**/mod.rs", "src/a/b/mod.rs"));
        assert!(!glob_match("src/*/mod.rs", "src/a/b/mod.rs"));
        assert!(glob_match("**", "a/b/c"));
        assert!(glob_match("a?c", "abc") && !glob_match("a?c", "a/c"));
    }

    #[test]
    fn ls_find_plan() {
        let c = ctx("lsfind", Mode::ReadOnly);
        fs::create_dir_all(c.root.join("src/deep")).unwrap();
        fs::write(c.root.join("src/deep/mod.rs"), "x").unwrap();
        fs::write(c.root.join("top.rs"), "abc").unwrap();
        fs::create_dir_all(c.root.join("target")).unwrap();
        fs::write(c.root.join("target/skip.rs"), "").unwrap();
        assert_eq!(run(&c, "ls", &a("{}")).unwrap(), "src/\ntarget/\ntop.rs\t3");
        assert_eq!(run(&c, "find", &a(r#"{"pattern":"*.rs"}"#)).unwrap(), "src/deep/mod.rs\ntop.rs");
        assert_eq!(run(&c, "find", &a(r#"{"pattern":"src/**/*.rs"}"#)).unwrap(), "src/deep/mod.rs");
        // outside the workspace needs approval; headless says no
        assert!(run(&c, "ls", &a(r#"{"path":".."}"#)).unwrap_err().starts_with("denied"));
        for i in 0..(MAX_LIST + 5) {
            fs::write(c.root.join(format!("f{i}.txt")), "").unwrap();
        }
        assert!(run(&c, "find", &a(r#"{"pattern":"*.txt"}"#)).unwrap().ends_with("(stopped at 500 matches)"));
        assert!(run(&c, "ls", &a("{}")).unwrap().contains("more not shown"));
        let p = run(&c, "plan", &a(r#"{"items":[{"step":"look","status":"completed"},{"step":"fix","status":"in_progress"}]}"#)).unwrap();
        assert_eq!(p, "[x] look\n[>] fix");
        assert_eq!(c.plan.borrow().len(), 2);
        assert!(run(&c, "plan", &a(r#"{"items":[{"step":"x","status":"done"}]}"#)).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn walks_do_not_follow_junctions() {
        let target = scratch("junction-target");
        fs::write(target.join("secret.txt"), "SECRETWORD").unwrap();
        let c = ctx("junction", Mode::ReadOnly);
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(c.root.join("inside"))
            .arg(&target)
            .stdout(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !made {
            eprintln!("mklink /J failed; skipping");
            return;
        }
        assert_eq!(run(&c, "find", &a(r#"{"pattern":"*.txt"}"#)).unwrap(), "no matches");
        assert_eq!(run(&c, "grep", &a(r#"{"pattern":"SECRETWORD"}"#)).unwrap(), "no matches");
        // naming the junction directly resolves outside the root: needs approval, headless says no
        assert!(run(&c, "grep", &a(r#"{"pattern":"SECRETWORD","path":"inside"}"#)).unwrap_err().starts_with("denied"));
    }

    #[test]
    fn key_files_need_approval() {
        assert!(is_secret_file(Path::new(".env")) && is_secret_file(Path::new("a/.ENV.local")));
        assert!(is_secret_file(Path::new("id_rsa.pub")) && is_secret_file(Path::new("server.pem")));
        assert!(!is_secret_file(Path::new(".env.example")) && !is_secret_file(Path::new("main.rs")));
        assert!(is_secret_file(Path::new("prod.env")) && is_secret_file(Path::new("x.PEM::$DATA")) && is_secret_file(Path::new("x.pem. .")));
        let c = ctx("secrets", Mode::WorkspaceWrite);
        fs::write(c.root.join(".env"), "API=TOPSECRET").unwrap();
        fs::write(c.root.join("ok.txt"), "TOPSECRET in a normal file").unwrap();
        // headless approval says no
        assert!(run(&c, "read", &a(r#"{"path":".env"}"#)).unwrap_err().starts_with("denied"));
        assert!(run(&c, "edit", &a(r#"{"path":".env","old_text":"API","new_text":"X"}"#)).unwrap_err().starts_with("denied"));
        assert!(run(&c, "grep", &a(r#"{"pattern":"TOPSECRET","path":".env"}"#)).unwrap_err().starts_with("denied"));
        assert_eq!(run(&c, "grep", &a(r#"{"pattern":"TOPSECRET"}"#)).unwrap(), "ok.txt:1: TOPSECRET in a normal file");
        // Windows name tricks that open the same file
        fs::write(c.root.join("x.pem"), "TOPSECRET").unwrap();
        for p in [r#"x.pem::$DATA"#, "x.pem.", "X.PEM"] {
            let r = run(&c, "read", &a(&format!(r#"{{"path":"{p}"}}"#)));
            assert!(r.as_ref().is_err_and(|e| e.starts_with("denied")) || r.as_ref().is_err_and(|e| !e.contains("TOPSECRET")), "{p}: {r:?}");
        }
        // the flag off: old behaviour
        let mut off = ctx("secrets-off", Mode::ReadOnly);
        off.protect_secrets = false;
        fs::write(off.root.join(".env"), "API=TOPSECRET").unwrap();
        assert!(run(&off, "read", &a(r#"{"path":".env"}"#)).unwrap().contains("TOPSECRET"));
    }

    #[cfg(windows)]
    #[test]
    fn dangling_link_is_not_followed() {
        let outside = scratch("dangling-outside");
        let c = ctx("dangling", Mode::WorkspaceWrite);
        let target = outside.join("planted.txt");
        // File symlinks need Developer Mode or admin; skip when Windows says no.
        if std::os::windows::fs::symlink_file(&target, c.root.join("link.txt")).is_err() {
            eprintln!("symlink_file not allowed; skipping");
            return;
        }
        let e = run(&c, "write", &a(r#"{"path":"link.txt","content":"x"}"#)).unwrap_err();
        assert!(e.contains("link target is missing"), "{e}");
        assert!(!target.exists());
    }

    #[test]
    fn custom_secret_vars_are_scrubbed() {
        let mut c = ctx("scrub", Mode::Yolo);
        c.secret_vars.push("MY_PROXY_KEY".into());
        std::env::set_var("MY_PROXY_KEY", "LEAKCHECK-custom");
        #[cfg(windows)]
        let out = run(&c, "bash", &a(r#"{"command":"echo [%MY_PROXY_KEY%]"}"#)).unwrap();
        #[cfg(not(windows))]
        let out = run(&c, "bash", &a(r#"{"command":"echo [$MY_PROXY_KEY]"}"#)).unwrap();
        std::env::remove_var("MY_PROXY_KEY");
        assert!(!out.contains("LEAKCHECK"), "{out}");
    }

    #[test]
    fn bash_runs_in_yolo_and_times_out() {
        let c = ctx("bash", Mode::Yolo);
        let out = run(&c, "bash", &a(r#"{"command":"echo hello"}"#)).unwrap();
        assert!(out.starts_with("exit code 0") && out.contains("hello"), "{out}");
        // Keys set for the CLI must not reach commands.
        std::env::set_var("ANTHROPIC_API_KEY", "sk-ant-LEAKCHECK-123");
        #[cfg(windows)]
        let leak = run(&c, "bash", &a(r#"{"command":"echo [%ANTHROPIC_API_KEY%]"}"#)).unwrap();
        #[cfg(not(windows))]
        let leak = run(&c, "bash", &a(r#"{"command":"echo [$ANTHROPIC_API_KEY]"}"#)).unwrap();
        std::env::remove_var("ANTHROPIC_API_KEY");
        assert!(!leak.contains("LEAKCHECK"), "{leak}");
        #[cfg(windows)]
        {
            let t = run(&c, "bash", &a(r#"{"command":"ping -n 5 127.0.0.1 >NUL","timeout_s":1}"#)).unwrap();
            assert!(t.starts_with("timed out"), "{t}");
        }
    }

    #[test]
    fn local_model_tool_dispatches_and_nvidia_key_scrubbed() {
        let mut c = ctx("local-model", Mode::Yolo);
        c.local_model_handler = Some(Box::new(|prompt, sys| {
            Ok(format!("sys={} prompt={}", sys.unwrap_or("none"), prompt))
        }));
        let out = run(&c, "local_model", &a(r#"{"prompt":"summarize","system":"be terse"}"#)).unwrap();
        assert_eq!(out, "sys=be terse prompt=summarize");

        std::env::set_var("NVIDIA_API_KEY", "nvapi-LEAKCHECK-999");
        #[cfg(windows)]
        let leak = run(&c, "bash", &a(r#"{"command":"echo [%NVIDIA_API_KEY%]"}"#)).unwrap();
        #[cfg(not(windows))]
        let leak = run(&c, "bash", &a(r#"{"command":"echo [$NVIDIA_API_KEY]"}"#)).unwrap();
        std::env::remove_var("NVIDIA_API_KEY");
        assert!(!leak.contains("LEAKCHECK"), "{leak}");
    }

    #[test]
    fn multi_workspace_supports_16_plus_folders_and_blocks_unattached() {
        let base = scratch("multi-ws");
        let primary = base.join("ws0");
        fs::create_dir_all(&primary).unwrap();
        let mut c = Ctx::new(&primary, Mode::WorkspaceWrite, base.join(".s"), Box::new(|_| false)).unwrap();

        let mut extra_dirs = Vec::new();
        for i in 1..=16 {
            let d = base.join(format!("ws{i}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("note.txt"), format!("folder-{i}")).unwrap();
            let canon_d = c.add_root(&d).unwrap();
            extra_dirs.push(canon_d);
        }
        assert_eq!(c.roots.len(), 17);

        for (idx, d) in extra_dirs.iter().enumerate() {
            let f = d.join("note.txt");
            assert!(c.is_inside(&f));
            let content = run(&c, "read", &a(&format!(r#"{{"path":"{}"}}"#, show(&f).replace('\\', "\\\\")))).unwrap();
            assert!(content.contains(&format!("folder-{}", idx + 1)));
        }

        let unattached = base.join("outside-17");
        fs::create_dir_all(&unattached).unwrap();
        let out_file = unattached.join("x.txt");
        fs::write(&out_file, "secret").unwrap();
        assert!(!c.is_inside(&out_file));
        assert!(run(&c, "write", &a(&format!(r#"{{"path":"{}","content":"no"}}"#, show(&out_file).replace('\\', "\\\\")))).is_err());
    }

    #[test]
    fn git_internals_need_approval_and_shell_allowlist_is_tight() {
        let c = ctx("gitcfg", Mode::WorkspaceWrite);
        fs::create_dir_all(c.root.join(".git")).unwrap();
        fs::write(c.root.join(".git/config"), "[core]\n").unwrap();
        // headless approval says no
        for p in [".git/config", ".GIT/config", ".git./config", ".git/hooks/pre-commit"] {
            let e = run(&c, "write", &a(&format!(r#"{{"path":"{p}","content":"[core]\n\tfsmonitor = evil\n"}}"#))).unwrap_err();
            assert!(e.starts_with("denied"), "{p}: {e}");
        }
        assert!(run(&c, "edit", &a(r#"{"path":".git/config","old_text":"[core]","new_text":"x"}"#)).unwrap_err().starts_with("denied"));
        assert_eq!(fs::read_to_string(c.root.join(".git/config")).unwrap(), "[core]\n");
        // ordinary files and look-alikes still go through
        run(&c, "write", &a(r#"{"path":".github/x.yml","content":"ok"}"#)).unwrap();
        run(&c, "write", &a(r#"{"path":"my.git/x","content":"ok"}"#)).unwrap();

        assert!(!is_safe_readonly_command("tree -o out.txt"));
        assert!(!is_safe_readonly_command("git diff --no-index a b"));
        assert!(!is_safe_readonly_command("git diff /etc/passwd /dev/null"));
        assert!(!is_safe_readonly_command("git diff ~/.ssh/id_rsa x"));
        assert!(!is_safe_readonly_command("git diff ../outside.txt x"));
        assert!(!is_safe_readonly_command(r"git diff C:\Users\x\.ssh\id_rsa x"));
        assert!(is_safe_readonly_command("git log main..feature"));
        assert!(is_safe_readonly_command("git diff HEAD~1"));
        // global options before the subcommand (-c, -C, --git-dir=, --exec-path=) never auto-run
        for cmd in ["git -c core.fsmonitor=calc status", "git -C sub status", "git --git-dir=sub status",
                    "git --exec-path=x status", "git diff --output=C:/x", "git log --output=out.txt"] {
            assert!(!is_safe_readonly_command(cmd), "{cmd}");
        }
        // auto-allowed git only where the root has its own .git (else a written bare repo is used)
        assert!(c.check_cmd("bash", &c.root, "run", Some("git status")).is_ok());
        let bare = ctx("gitbare", Mode::WorkspaceWrite);
        assert!(bare.check_cmd("bash", &bare.root, "run", Some("git status")).unwrap_err().starts_with("denied"));
        assert!(bare.check_cmd("bash", &bare.root, "run", Some("ls")).is_ok());
    }

    #[test]
    fn write_and_edit_are_atomic_and_keep_mode() {
        let c = ctx("atomic", Mode::WorkspaceWrite);
        run(&c, "write", &a(r#"{"path":"run.sh","content":"echo one\n"}"#)).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(c.root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
        }
        run(&c, "edit", &a(r#"{"path":"run.sh","old_text":"one","new_text":"two"}"#)).unwrap();
        assert_eq!(fs::read_to_string(c.root.join("run.sh")).unwrap(), "echo two\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(c.root.join("run.sh")).unwrap().permissions().mode() & 0o777, 0o755);
        }
        let leftovers: Vec<_> = fs::read_dir(&c.root).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".tmp.")).collect();
        assert!(leftovers.is_empty());
        // read-only files are refused, as a plain write would be
        let mut ro = fs::metadata(c.root.join("run.sh")).unwrap().permissions();
        ro.set_readonly(true);
        fs::set_permissions(c.root.join("run.sh"), ro.clone()).unwrap();
        assert!(run(&c, "write", &a(r#"{"path":"run.sh","content":"x"}"#)).is_err());
        #[allow(clippy::permissions_set_readonly_false)] // test cleanup: temp dir only
        ro.set_readonly(false);
        fs::set_permissions(c.root.join("run.sh"), ro).unwrap();
        // read streams lines and honours offset/limit past the end
        let big: String = (1..=5000).map(|i| format!("line{i}\n")).collect();
        run(&c, "write", &a(&format!(r#"{{"path":"big.txt","content":"{}"}}"#, big.replace('\n', "\\n")))).unwrap();
        assert_eq!(run(&c, "read", &a(r#"{"path":"big.txt","offset":4999,"limit":5}"#)).unwrap(), "4999\tline4999\n5000\tline5000");
        assert_eq!(run(&c, "read", &a(r#"{"path":"big.txt","offset":9000}"#)).unwrap(), "(empty)");
    }

    #[test]
    fn glob_match_does_not_hang_on_repeated_wildcards() {
        let pat = "*a*a*a*a*a*a*a*a*a*b";
        let name = "a".repeat(45);
        assert!(!glob_match(pat, &name));
        assert!(glob_match(pat, &format!("{name}b")));
    }

    #[test]
    fn orthogonal_permissions_and_access_levels() {
        use AccessLevel as A;
        use Decision::*;
        use PermissionMode as P;

        // Plan denies all writes/bash even under Full access
        assert_eq!(decide_combined(P::Plan, A::Full, "read", true, None), Allow);
        assert_eq!(decide_combined(P::Plan, A::Full, "write", true, None), Deny);
        assert_eq!(decide_combined(P::Plan, A::Full, "bash", true, Some("ls")), Deny);

        // Strict access asks even under AcceptEdits / Auto permissions
        assert_eq!(decide_combined(P::AcceptEdits, A::Strict, "write", true, None), Ask);
        assert_eq!(decide_combined(P::Auto, A::Strict, "bash", true, Some("ls")), Ask);

        // Auto access auto-allows safe read-only commands and asks for chaining, file reads, or writes
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("ls")), Allow);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("git status")), Allow);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("git diff HEAD~1")), Allow);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("ls && rm -rf .")), Ask);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("cat .env")), Ask);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("cargo test")), Ask);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("rg --pre sh x")), Ask);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("find . -okdir sh ;")), Ask);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("git diff --output=out.txt")), Ask);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("git branch --delete tmp")), Ask);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "bash", true, Some("peridot memory record")), Ask);

        // Manual asks even under Auto access
        assert_eq!(decide_combined(P::Manual, A::Auto, "write", true, None), Ask);
        assert_eq!(decide_combined(P::Manual, A::Auto, "bash", true, Some("ls")), Ask);

        // Auto + Full unlocks all
        assert_eq!(decide_combined(P::Auto, A::Full, "write", false, None), Allow);
        assert_eq!(decide_combined(P::Auto, A::Full, "bash", true, Some("rm -rf x")), Allow);
    }

    #[test]
    fn bash_exec_returns_when_a_background_child_holds_the_pipe() {
        let c = ctx("bash-held-pipe", Mode::Yolo);
        #[cfg(windows)]
        let cmd = "echo before& start /b ping -n 8 127.0.0.1 >NUL";
        #[cfg(not(windows))]
        let cmd = "echo before; sleep 7 &";
        let started = Instant::now();
        let r = bash_exec(&c, cmd, 60).unwrap();
        assert_eq!(r.exit_code, Some(0));
        assert!(!r.timed_out);
        assert!(r.output.contains("before"), "{:?}", r.output);
        assert!(started.elapsed() < Duration::from_secs(5), "{:?}", started.elapsed());
    }

    #[test]
    fn bash_schema_says_redirected_output_is_silence() {
        let (_, _, schema) = specs().into_iter().find(|s| s.0 == "bash").unwrap();
        assert!(pjson::dumps(&schema).contains("redirected to a file counts as none"));
    }

    #[test]
    fn bash_idle_timeout_kills_silence_but_not_steady_output() {
        let c = ctx("bash-idle", Mode::Yolo);
        #[cfg(windows)]
        let (silent, chatty) = ("ping -n 8 127.0.0.1 >NUL", "ping -n 5 127.0.0.1");
        #[cfg(not(windows))]
        let (silent, chatty) = ("sleep 7", "for i in 1 2 3 4 5; do echo $i; sleep 1; done");
        let dead = bash_exec_idle(&c, silent, 30, 1).unwrap();
        assert!(dead.timed_out && dead.idle, "{dead:?}");
        assert!(dead.duration_ms < 5000, "duration_ms={}", dead.duration_ms);
        let live = bash_exec_idle(&c, chatty, 30, 3).unwrap();
        assert_eq!(live.exit_code, Some(0), "{live:?}");
        assert!(!live.idle);
        let args = format!(r#"{{"command":"{silent}","idle_timeout_s":1}}"#);
        let told = run(&c, "bash", &a(&args)).unwrap();
        assert!(told.contains("no output for 1s"), "{told}");
    }

    #[test]
    fn bash_exec_captures_exit_code_timing_and_unique_temp_files() {
        let c = ctx("bash-exec", Mode::Yolo);
        let ok = bash_exec(&c, "echo structured", 10).unwrap();
        assert_eq!(ok.exit_code, Some(0));
        assert!(!ok.timed_out);
        assert!(ok.output.contains("structured"), "{:?}", ok.output);
        assert!(ok.full_output_path.is_none());

        #[cfg(windows)]
        let fail_cmd = "exit /b 7";
        #[cfg(not(windows))]
        let fail_cmd = "exit 7";
        let fail = bash_exec(&c, fail_cmd, 10).unwrap();
        assert_eq!(fail.exit_code, Some(7));
        assert!(!fail.timed_out);

        #[cfg(windows)]
        let timeout_cmd = "ping -n 5 127.0.0.1 >NUL";
        #[cfg(not(windows))]
        let timeout_cmd = "sleep 5";
        let timed = bash_exec(&c, timeout_cmd, 1).unwrap();
        assert!(timed.timed_out);
        assert_eq!(timed.exit_code, None);
        assert!(timed.duration_ms >= 900, "duration_ms={}", timed.duration_ms);

        // Large outputs get collision-safe temp filenames across sequential and parallel calls.
        let big_file = c.root.join("big_out.txt");
        fs::write(&big_file, "x".repeat(MAX_OUT + 500)).unwrap();
        #[cfg(windows)]
        let print_big = "type big_out.txt";
        #[cfg(not(windows))]
        let print_big = "cat big_out.txt";

        let r1 = bash_exec(&c, print_big, 10).unwrap();
        let r2 = bash_exec(&c, print_big, 10).unwrap();
        let p1 = r1.full_output_path.expect("r1 should spill full output");
        let p2 = r2.full_output_path.expect("r2 should spill full output");
        assert_ne!(p1, p2);
        let pid_tag = format!("-{}-", std::process::id());
        assert!(p1.file_name().unwrap().to_string_lossy().contains(&pid_tag));
        assert!(p2.file_name().unwrap().to_string_lossy().contains(&pid_tag));
        assert!(p1.exists() && p2.exists());

        // Parallel calls also produce distinct files.
        let root_a = c.root.clone();
        let scratch_a = c.scratch.clone();
        let root_b = c.root.clone();
        let scratch_b = c.scratch.clone();
        let t1 = std::thread::spawn(move || {
            let cx = Ctx::new(&root_a, Mode::Yolo, scratch_a, Box::new(|_| false)).unwrap();
            bash_exec(&cx, print_big, 10).unwrap().full_output_path.unwrap()
        });
        let t2 = std::thread::spawn(move || {
            let cx = Ctx::new(&root_b, Mode::Yolo, scratch_b, Box::new(|_| false)).unwrap();
            bash_exec(&cx, print_big, 10).unwrap().full_output_path.unwrap()
        });
        assert_ne!(t1.join().unwrap(), t2.join().unwrap());

        // bash() preserves truncation formatting.
        let formatted = bash(&c, print_big, 10, 0).unwrap();
        assert!(formatted.starts_with("exit code 0 (output truncated, full output: "));
    }

    #[test]
    fn delegate_tool_passes_decide_combined_and_dispatches() {
        use AccessLevel as A;
        use Decision::*;
        use PermissionMode as P;

        assert_eq!(decide_combined(P::Plan, A::Strict, "delegate", true, None), Allow);
        assert_eq!(decide_combined(P::Manual, A::Auto, "delegate", true, None), Allow);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "delegate", false, None), Allow);

        assert!(specs().iter().any(|(n, _, _)| *n == "delegate"));

        let mut c = ctx("delegate-tool", Mode::ReadOnly);
        let unconfigured = run(&c, "delegate", &a(r#"{"role":"reviewer","prompt":"check diff"}"#)).unwrap_err();
        assert!(unconfigured.contains("unavailable"));

        c.delegate_handler = Some(Box::new(|role, prompt, sys| {
            Ok(format!("role={role} sys={} prompt={prompt}", sys.unwrap_or("none")))
        }));
        let out = run(
            &c,
            "delegate",
            &a(r#"{"role":"planner","prompt":"design X","system":"be concise"}"#),
        )
        .unwrap();
        assert_eq!(out, "role=planner sys=be concise prompt=design X");

        // local_model falls back to delegate("local", ...) when local_model_handler is None
        let local_out = run(&c, "local_model", &a(r#"{"prompt":"ping"}"#)).unwrap();
        assert_eq!(local_out, "role=local sys=none prompt=ping");
    }

    #[test]
    fn decision_hook_and_last_bash_exit_code_are_captured() {
        let seen = Rc::new(RefCell::new(Vec::new()));
        let seen_hook = Rc::clone(&seen);
        let mut c = ctx("decision-hook", Mode::WorkspaceWrite);
        c.decision_hook = Some(Box::new(move |tool, _what, outcome| {
            seen_hook.borrow_mut().push((tool.to_string(), outcome));
        }));
        c.approve = Box::new(|what| what.contains("echo ok"));

        fs::write(c.root.join("note.txt"), "hello").unwrap();
        run(&c, "read", &a(r#"{"path":"note.txt"}"#)).unwrap();
        run(&c, "bash", &a(r#"{"command":"echo ok"}"#)).unwrap();
        assert_eq!(*c.last_bash_exit_code.borrow(), Some(0));

        #[cfg(windows)]
        let fail_cmd = "exit /b 4";
        #[cfg(not(windows))]
        let fail_cmd = "exit 4";
        // `approve` returns false for `fail_cmd` -> AskNo
        assert!(run(&c, "bash", &a(&format!(r#"{{"command":"{fail_cmd}"}}"#))).is_err());
        assert_eq!(*c.last_bash_exit_code.borrow(), None);

        // Allow + run failing bash -> records exit code 4, then cleared on next non-bash tool
        c.approve = Box::new(|_| true);
        run(&c, "bash", &a(&format!(r#"{{"command":"{fail_cmd}"}}"#))).unwrap();
        assert_eq!(*c.last_bash_exit_code.borrow(), Some(4));
        run(&c, "read", &a(r#"{"path":"note.txt"}"#)).unwrap();
        assert_eq!(*c.last_bash_exit_code.borrow(), None);

        // Deny in Plan mode
        c.set_policies(PermissionMode::Plan, AccessLevel::Auto);
        assert!(run(&c, "write", &a(r#"{"path":"x.txt","content":"no"}"#)).is_err());

        let log = seen.borrow().clone();
        assert_eq!(
            log,
            vec![
                ("read".to_string(), DecisionOutcome::Allow),
                ("bash".to_string(), DecisionOutcome::AskYes),
                ("bash".to_string(), DecisionOutcome::AskNo),
                ("bash".to_string(), DecisionOutcome::AskYes),
                ("read".to_string(), DecisionOutcome::Allow),
                ("write".to_string(), DecisionOutcome::Deny),
            ]
        );
    }

    #[test]
    fn mcp_permission_matrix_and_dispatch() {
        use AccessLevel as A;
        use Decision::*;
        use PermissionMode as P;

        // decide_combined never auto-allows mcp__ even under Auto + Full.
        assert_eq!(decide_combined(P::Plan, A::Full, "mcp__srv__tool", true, None), Deny);
        assert_eq!(decide_combined(P::Manual, A::Strict, "mcp__srv__tool", true, None), Ask);
        assert_eq!(decide_combined(P::AcceptEdits, A::Auto, "mcp__srv__tool", true, None), Ask);
        assert_eq!(decide_combined(P::Auto, A::Full, "mcp__srv__tool", true, None), Ask);

        let tool_name = "mcp__stub__echo";
        let asked_count = Rc::new(RefCell::new(0usize));
        let asked_c = Rc::clone(&asked_count);

        let mut c = ctx("mcp-perm", Mode::Yolo);
        c.approve = Box::new(move |_| {
            *asked_c.borrow_mut() += 1;
            false
        });
        c.mcp_handler = Some(Box::new(|name, args| {
            let msg = args.get("msg").and_then(Value::as_str).unwrap_or("");
            Ok(format!("dispatched:{name}:{msg}"))
        }));

        // 1. Default policy under Auto + Full (Mode::Yolo): asks and is denied when approve returns false.
        let err = run(&c, tool_name, &a(r#"{"msg":"hi"}"#)).unwrap_err();
        assert!(err.starts_with("denied"), "{err}");
        assert_eq!(*asked_count.borrow(), 1);

        // 2. Plan mode with read_only = false: denied immediately without asking (even if auto_allow = true).
        c.set_policies(P::Plan, A::Full);
        c.mcp_policies.insert(
            tool_name.into(),
            mcp::McpToolPolicy { auto_allow: true, read_only: false },
        );
        let err = run(&c, tool_name, &a(r#"{"msg":"hi"}"#)).unwrap_err();
        assert!(err.starts_with("denied"), "{err}");
        assert_eq!(*asked_count.borrow(), 1);

        // 3. Plan mode with read_only = true and auto_allow = false: asks (and dispatches when approved).
        c.mcp_policies.insert(
            tool_name.into(),
            mcp::McpToolPolicy { auto_allow: false, read_only: true },
        );
        assert!(run(&c, tool_name, &a(r#"{"msg":"hi"}"#)).unwrap_err().starts_with("denied"));
        assert_eq!(*asked_count.borrow(), 2);

        let asked_yes = Rc::clone(&asked_count);
        c.approve = Box::new(move |_| {
            *asked_yes.borrow_mut() += 1;
            true
        });
        let out = run(&c, tool_name, &a(r#"{"msg":"plan-ro"}"#)).unwrap();
        assert_eq!(out, "dispatched:mcp__stub__echo:plan-ro");
        assert_eq!(*asked_count.borrow(), 3);

        // 4. Manual mode asks even when auto_allow = true.
        c.set_policies(P::Manual, A::Full);
        c.mcp_policies.insert(
            tool_name.into(),
            mcp::McpToolPolicy { auto_allow: true, read_only: false },
        );
        let out = run(&c, tool_name, &a(r#"{"msg":"manual"}"#)).unwrap();
        assert_eq!(out, "dispatched:mcp__stub__echo:manual");
        assert_eq!(*asked_count.borrow(), 4);

        // 5. AcceptEdits / Auto with auto_allow = true skips prompt.
        c.set_policies(P::AcceptEdits, A::Auto);
        let out = run(&c, tool_name, &a(r#"{"msg":"auto"}"#)).unwrap();
        assert_eq!(out, "dispatched:mcp__stub__echo:auto");
        assert_eq!(*asked_count.borrow(), 4);
    }

    #[test]
    fn multi_root_relative_read_fallback_and_ambiguous_rejection() {
        let base = test_scratch_dir("multi_root_rel");
        let _ = fs::remove_dir_all(&base);
        let r1 = base.join("primary");
        let r2 = base.join("extra_a");
        let r3 = base.join("extra_b");
        fs::create_dir_all(&r1).unwrap();
        fs::create_dir_all(&r2).unwrap();
        fs::create_dir_all(&r3).unwrap();
        fs::write(r2.join("only_a.txt"), "alpha").unwrap();
        fs::write(r2.join("both.txt"), "from-a").unwrap();
        fs::write(r3.join("both.txt"), "from-b").unwrap();

        let mut c = Ctx::new(&r1, Mode::ReadOnly, base.join("scratch"), Box::new(|_| false)).unwrap();
        c.add_root(&r2).unwrap();
        c.add_root(&r3).unwrap();

        let got = run(&c, "read", &obj([("path", "only_a.txt".into())])).unwrap();
        assert!(got.contains("alpha"), "got: {got}");

        let err = run(&c, "read", &obj([("path", "both.txt".into())])).unwrap_err();
        assert!(err.contains("ambiguous"), "unexpected err: {err}");

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn edit_trailing_whitespace_unique_fallback_works_and_rejects_ambiguous() {
        let base = test_scratch_dir("edit_ws_fallback");
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let f = base.join("sample.rs");
        fs::write(&f, "fn main() {   \n    let x = 1;  \n}\n").unwrap();

        let c = Ctx::new(&base, Mode::WorkspaceWrite, base.join("scratch"), Box::new(|_| false)).unwrap();
        let res = run(
            &c,
            "edit",
            &obj([
                ("path", "sample.rs".into()),
                ("old_text", "fn main() {\n    let x = 1;".into()),
                ("new_text", "fn main() {\n    let x = 2;".into()),
            ]),
        )
        .unwrap();
        assert!(res.contains("trailing-whitespace match"), "got: {res}");
        assert!(fs::read_to_string(&f).unwrap().contains("let x = 2;"));

        let f2 = base.join("dup.txt");
        fs::write(&f2, "alpha  \nalpha\n").unwrap();
        let err = run(
            &c,
            "edit",
            &obj([
                ("path", "dup.txt".into()),
                ("old_text", "alpha".into()),
                ("new_text", "beta".into()),
            ]),
        );
        // Two literal substring matches ("alpha" in "alpha  " and "alpha") -> rejected by exact match count == 2
        assert!(err.is_err());
        let err_msg = err.unwrap_err();
        assert!(err_msg.contains("occurs 2 times"), "got: {err_msg}");
        fs::write(&f2, "gamma  \ngamma   \n").unwrap();
        let err2 = run(
            &c,
            "edit",
            &obj([
                ("path", "dup.txt".into()),
                ("old_text", "gamma ".into()),
                ("new_text", "delta".into()),
            ]),
        )
        .unwrap_err();
        assert!(err2.contains("multiple locations") || err2.contains("occurs 2 times"), "got: {err2}");

        // Reparse escape check permits normal paths inside root
        reject_reparse_escape(&c.roots, &f).unwrap();
        let _ = fs::remove_dir_all(&base);
    }
}
