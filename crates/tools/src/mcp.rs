// Engineered by uncoalesced
//! Zero-dependency newline-delimited JSON-RPC 2.0 stdio MCP client.

use pjson::{obj, Value};
use std::collections::{BTreeMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

/// Maximum single JSON-RPC line accepted from an MCP server (16 MB).
pub const MAX_MCP_LINE_BYTES: usize = 16 * 1024 * 1024;
/// Maximum stderr bytes retained per MCP server process (64 KB).
pub const MAX_STDERR_BYTES: usize = 64 * 1024;
/// Maximum exposed tool name length required by model provider APIs.
pub const MAX_TOOL_NAME_LEN: usize = 64;
/// MCP protocol version advertised during `initialize`.
pub const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

const MAX_TOOLS_LIST_PAGES: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub pass_env: Vec<String>,
    pub auto_allow: bool,
    pub read_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct McpToolPolicy {
    pub auto_allow: bool,
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct McpToolInfo {
    pub exposed_name: String,
    pub server: String,
    pub remote_name: String,
    pub description: String,
    pub parameters: Value,
    pub policy: McpToolPolicy,
}

#[derive(Default)]
struct PartialServerConfig {
    command: Option<String>,
    args: Vec<String>,
    pass_env: Vec<String>,
    auto_allow: bool,
    read_only: bool,
}

fn parse_bool(key: &str, raw: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!("invalid boolean '{other}' for '{key}' (expected true or false)")),
    }
}

fn parse_semicolon_list(raw: &str) -> Vec<String> {
    raw.split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn validate_server_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("MCP server name cannot be empty".into());
    }
    if trimmed != name {
        return Err(format!("MCP server name '{name}' must not have leading/trailing whitespace"));
    }
    if name.contains("__") {
        return Err(format!("MCP server name '{name}' must not contain '__'"));
    }
    Ok(())
}

/// Parse `[mcp.NAME]` flat keys (`mcp.<name>.command`, `args`, `pass_env`, `auto_allow`, `read_only`).
pub fn configs_from_map(cfg: &BTreeMap<String, String>) -> Result<Vec<McpServerConfig>, String> {
    let mut partial: BTreeMap<String, PartialServerConfig> = BTreeMap::new();
    for (k, v) in cfg {
        let Some(rest) = k.strip_prefix("mcp.") else {
            continue;
        };
        let Some((name, field)) = rest.rsplit_once('.') else {
            return Err(format!("invalid MCP config key '{k}' (expected mcp.<name>.<field>)"));
        };
        validate_server_name(name)?;
        let entry = partial.entry(name.to_string()).or_default();
        match field {
            "command" => {
                let cmd = v.trim();
                if cmd.is_empty() {
                    return Err(format!("empty command for MCP server '{name}'"));
                }
                entry.command = Some(cmd.to_string());
            }
            "args" => entry.args = parse_semicolon_list(v),
            "pass_env" => entry.pass_env = parse_semicolon_list(v),
            "auto_allow" => entry.auto_allow = parse_bool(k, v)?,
            "read_only" => entry.read_only = parse_bool(k, v)?,
            other => return Err(format!("unknown MCP config field '{other}' in '{k}'")),
        }
    }

    let mut out = Vec::with_capacity(partial.len());
    for (name, p) in partial {
        let command = p
            .command
            .ok_or_else(|| format!("missing 'command' for MCP server '{name}'"))?;
        out.push(McpServerConfig {
            name,
            command,
            args: p.args,
            pass_env: p.pass_env,
            auto_allow: p.auto_allow,
            read_only: p.read_only,
        });
    }
    Ok(out)
}

fn sanitize_ident_part(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect()
}

/// Format `mcp__<server>__<tool>` sanitized to `[a-zA-Z0-9_-]` and capped at 64 chars.
pub fn expose_tool_name(server: &str, remote_tool: &str) -> Result<String, String> {
    validate_server_name(server)?;
    if remote_tool.trim().is_empty() {
        return Err(format!("MCP server '{server}' returned an empty tool name"));
    }
    let clean_server = sanitize_ident_part(server);
    if clean_server.contains("__") {
        return Err(format!(
            "MCP server name '{server}' sanitizes to '{clean_server}' which contains '__'"
        ));
    }
    let clean_tool = sanitize_ident_part(remote_tool);
    let full = format!("mcp__{clean_server}__{clean_tool}");
    if full.len() <= MAX_TOOL_NAME_LEN {
        return Ok(full);
    }
    let digest = crate::sha256::sha256_hex(full.as_bytes());
    let hash8 = &digest[..8];
    let prefix = &full[..55];
    let truncated = format!("{prefix}_{hash8}");
    debug_assert_eq!(truncated.len(), MAX_TOOL_NAME_LEN);
    Ok(truncated)
}

fn is_secret_var(name: &str, secret_vars: &[String]) -> bool {
    #[cfg(windows)]
    {
        secret_vars.iter().any(|s| s.eq_ignore_ascii_case(name))
    }
    #[cfg(not(windows))]
    {
        secret_vars.iter().any(|s| s == name)
    }
}

fn is_baseline_runtime_env(name: &str) -> bool {
    const BASELINE: &[&str] = &[
        "PATH",
        "HOME",
        "USERPROFILE",
        "HOMEDRIVE",
        "HOMEPATH",
        "SYSTEMROOT",
        "SYSTEMDRIVE",
        "WINDIR",
        "COMSPEC",
        "PATHEXT",
        "TEMP",
        "TMP",
        "TMPDIR",
        "APPDATA",
        "LOCALAPPDATA",
        "PROGRAMDATA",
        "PROGRAMFILES",
        "COMMONPROGRAMFILES",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "TERM",
        "SSL_CERT_FILE",
        "SSL_CERT_DIR",
        "PERIDOT_HOME",
        "PERIDOT_TEST_SCRATCH",
        "PERIDOT_CLI_CONFIG",
        "PERIDOT_CLI_SCRATCH",
    ];
    BASELINE.iter().any(|b| b.eq_ignore_ascii_case(name))
}

fn configure_child_env(cmd: &mut Command, pass_env: &[String], secret_vars: &[String]) {
    if !pass_env.is_empty() {
        cmd.env_clear();
        for (k, v) in std::env::vars_os() {
            let k_str = k.to_string_lossy();
            if is_baseline_runtime_env(&k_str) && !is_secret_var(&k_str, secret_vars) {
                cmd.env(&k, &v);
            }
        }
        for var in pass_env {
            if !is_secret_var(var, secret_vars) {
                if let Some(val) = std::env::var_os(var) {
                    cmd.env(var, val);
                }
            }
        }
    }
    for var in secret_vars {
        cmd.env_remove(var);
    }
}

fn spawn_stderr_drain(stderr: Option<Box<dyn Read + Send>>, buf: Arc<Mutex<Vec<u8>>>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(mut r) = stderr else {
            return;
        };
        let mut chunk = [0u8; 4096];
        let mut clipped = false;
        loop {
            match r.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut guard) = buf.lock() {
                        let avail = MAX_STDERR_BYTES.saturating_sub(guard.len());
                        if avail > 0 {
                            let take = n.min(avail);
                            guard.extend_from_slice(&chunk[..take]);
                            if take < n {
                                clipped = true;
                            }
                        } else {
                            clipped = true;
                        }
                    }
                }
            }
        }
        if clipped {
            if let Ok(mut guard) = buf.lock() {
                const SUFFIX: &[u8] = b"\n...[stderr truncated at 64 KB]";
                let keep = MAX_STDERR_BYTES.saturating_sub(SUFFIX.len());
                if guard.len() > keep {
                    guard.truncate(keep);
                }
                guard.extend_from_slice(SUFFIX);
            }
        }
    })
}

fn read_capped_line<R: BufRead>(reader: &mut R, max_bytes: usize) -> Result<Option<String>, String> {
    let mut buf = Vec::new();
    loop {
        let chunk = reader
            .fill_buf()
            .map_err(|e| format!("MCP stdout read error: {e}"))?;
        if chunk.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            break;
        }
        if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len() + take > max_bytes {
                reader.consume(take);
                return Err(format!("MCP response line exceeded {max_bytes} byte cap"));
            }
            buf.extend_from_slice(&chunk[..take]);
            reader.consume(take);
            break;
        } else {
            let len = chunk.len();
            if buf.len() + len > max_bytes {
                reader.consume(len);
                return Err(format!("MCP response line exceeded {max_bytes} byte cap"));
            }
            buf.extend_from_slice(chunk);
            reader.consume(len);
        }
    }
    while matches!(buf.last(), Some(b'\n' | b'\r')) {
        buf.pop();
    }
    String::from_utf8(buf)
        .map(Some)
        .map_err(|e| format!("MCP stdout invalid UTF-8: {e}"))
}

pub struct McpClient {
    server_name: String,
    policy: McpToolPolicy,
    next_id: AtomicI64,
    reader: Box<dyn BufRead + Send>,
    writer: Option<Box<dyn Write + Send>>,
    child: Option<Child>,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
    stderr_thread: Option<JoinHandle<()>>,
    tools: Vec<McpToolInfo>,
}

impl Drop for McpClient {
    fn drop(&mut self) {
        // Close stdin first to give child a clean EOF signal before process-tree termination.
        self.writer.take();
        if let Some(mut child) = self.child.take() {
            crate::kill_process_tree(&mut child);
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }
}

impl McpClient {
    /// Spawn a stdio MCP server process, perform the MCP handshake, and discover its tools.
    pub fn spawn(
        cfg: &McpServerConfig,
        cwd: &Path,
        secret_vars: &[String],
    ) -> Result<Self, String> {
        validate_server_name(&cfg.name)?;
        if cfg.command.trim().is_empty() {
            return Err(format!("empty command for MCP server '{}'", cfg.name));
        }

        let mut cmd = Command::new(&cfg.command);
        cmd.args(&cfg.args)
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }
        configure_child_env(&mut cmd, &cfg.pass_env, secret_vars);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to spawn MCP server '{}' ({}): {e}", cfg.name, cfg.command))?;

        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| format!("MCP server '{}' missing stdin pipe", cfg.name))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| format!("MCP server '{}' missing stdout pipe", cfg.name))?;
        let stderr = child.stderr.take().map(|s| Box::new(s) as Box<dyn Read + Send>);

        let stderr_buf = Arc::new(Mutex::new(Vec::new()));
        let stderr_thread = Some(spawn_stderr_drain(stderr, Arc::clone(&stderr_buf)));

        let policy = McpToolPolicy {
            auto_allow: cfg.auto_allow,
            read_only: cfg.read_only,
        };

        let mut client = Self {
            server_name: cfg.name.clone(),
            policy,
            next_id: AtomicI64::new(1),
            reader: Box::new(BufReader::new(stdout)),
            writer: Some(Box::new(stdin)),
            child: Some(child),
            stderr_buf,
            stderr_thread,
            tools: Vec::new(),
        };
        client.handshake_and_discover()?;
        Ok(client)
    }

    /// Connect over arbitrary buffered reader/writer pipes (useful for tests).
    pub fn from_io(
        server_name: &str,
        reader: Box<dyn BufRead + Send>,
        writer: Box<dyn Write + Send>,
        policy: McpToolPolicy,
    ) -> Result<Self, String> {
        validate_server_name(server_name)?;
        let mut client = Self {
            server_name: server_name.to_string(),
            policy,
            next_id: AtomicI64::new(1),
            reader,
            writer: Some(writer),
            child: None,
            stderr_buf: Arc::new(Mutex::new(Vec::new())),
            stderr_thread: None,
            tools: Vec::new(),
        };
        client.handshake_and_discover()?;
        Ok(client)
    }

    pub fn server_name(&self) -> &str {
        &self.server_name
    }

    pub fn tools(&self) -> &[McpToolInfo] {
        &self.tools
    }

    pub fn stderr_snapshot(&self) -> String {
        self.stderr_buf
            .lock()
            .map(|g| String::from_utf8_lossy(&g).into_owned())
            .unwrap_or_default()
    }

    fn with_stderr_context(&self, msg: String) -> String {
        let err = self.stderr_snapshot();
        let trimmed = err.trim();
        if trimmed.is_empty() {
            msg
        } else {
            format!("{msg} (stderr: {trimmed})")
        }
    }

    fn send_json(&mut self, val: &Value) -> Result<(), String> {
        let line = pjson::dumps(val);
        let Some(writer) = self.writer.as_mut() else {
            return Err(format!("MCP server '{}' stdin is closed", self.server_name));
        };
        writer
            .write_all(line.as_bytes())
            .and_then(|_| writer.write_all(b"\n"))
            .and_then(|_| writer.flush())
            .map_err(|e| self.with_stderr_context(format!("MCP server '{}' write failed: {e}", self.server_name)))
    }

    fn send_notification(&mut self, method: &str, params: Option<Value>) -> Result<(), String> {
        let msg = match params {
            Some(p) => obj([
                ("jsonrpc", "2.0".into()),
                ("method", method.into()),
                ("params", p),
            ]),
            None => obj([("jsonrpc", "2.0".into()), ("method", method.into())]),
        };
        self.send_json(&msg)
    }

    fn rpc_call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let req = obj([
            ("jsonrpc", "2.0".into()),
            ("id", id.into()),
            ("method", method.into()),
            ("params", params),
        ]);
        self.send_json(&req)?;

        loop {
            let line = match read_capped_line(&mut self.reader, MAX_MCP_LINE_BYTES) {
                Ok(Some(l)) => l,
                Ok(None) => {
                    return Err(self.with_stderr_context(format!(
                        "MCP server '{}' closed stdout during '{method}'",
                        self.server_name
                    )));
                }
                Err(e) => return Err(self.with_stderr_context(e)),
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val = pjson::parse(trimmed).map_err(|e| {
                self.with_stderr_context(format!(
                    "MCP server '{}' returned invalid JSON during '{method}': {e}",
                    self.server_name
                ))
            })?;
            let Some(map) = val.as_obj() else {
                continue;
            };

            let id_val = map.get("id");
            let has_method = map.contains_key("method");
            // Server notifications have no `id` (or `id: null` with a `method`).
            if id_val.is_none() || (has_method && matches!(id_val, Some(Value::Null))) {
                continue;
            }

            if let Some(Value::Null) = id_val {
                if let Some(err_val) = map.get("error") {
                    return Err(format_rpc_error(&self.server_name, method, err_val));
                }
                continue;
            }

            let resp_id = id_val.and_then(|v| v.as_int());
            if resp_id != Some(id) {
                if has_method {
                    // Reject unexpected server-to-client requests politely so the server does not hang.
                    if let Some(req_id) = id_val.cloned() {
                        let err_resp = obj([
                            ("jsonrpc", "2.0".into()),
                            ("id", req_id),
                            (
                                "error",
                                obj([
                                    ("code", (-32601i64).into()),
                                    ("message", "Method not found".into()),
                                ]),
                            ),
                        ]);
                        let _ = self.send_json(&err_resp);
                    }
                }
                continue;
            }

            if let Some(err_val) = map.get("error") {
                return Err(format_rpc_error(&self.server_name, method, err_val));
            }
            return map
                .get("result")
                .cloned()
                .ok_or_else(|| format!("MCP server '{}' response to '{method}' missing 'result'", self.server_name));
        }
    }

    fn handshake_and_discover(&mut self) -> Result<(), String> {
        let init_params = obj([
            ("protocolVersion", MCP_PROTOCOL_VERSION.into()),
            ("capabilities", obj([])),
            (
                "clientInfo",
                obj([("name", "peridot-cli".into()), ("version", env!("CARGO_PKG_VERSION").into())]),
            ),
        ]);
        let _init_res = self.rpc_call("initialize", init_params)?;
        self.send_notification("notifications/initialized", None)?;

        let mut discovered = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOLS_LIST_PAGES {
            let params = match &cursor {
                Some(c) => obj([("cursor", c.as_str().into())]),
                None => obj([]),
            };
            let res = self.rpc_call("tools/list", params)?;
            let tools_arr = res
                .get("tools")
                .and_then(Value::as_arr)
                .ok_or_else(|| format!("MCP server '{}' tools/list result missing 'tools' array", self.server_name))?;

            for item in tools_arr {
                let Some(remote_name) = item.get("name").and_then(Value::as_str) else {
                    return Err(format!(
                        "MCP server '{}' tools/list entry missing string 'name'",
                        self.server_name
                    ));
                };
                let exposed_name = expose_tool_name(&self.server_name, remote_name)?;
                let description = item
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let parameters = match item.get("inputSchema") {
                    Some(v) if v.as_obj().is_some() => v.clone(),
                    _ => obj([("type", "object".into()), ("properties", obj([]))]),
                };
                discovered.push(McpToolInfo {
                    exposed_name,
                    server: self.server_name.clone(),
                    remote_name: remote_name.to_string(),
                    description,
                    parameters,
                    policy: self.policy,
                });
            }

            let next = res
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            if next.is_none() {
                break;
            }
            cursor = next;
        }
        self.tools = discovered;
        Ok(())
    }

    pub fn call_tool(&mut self, remote_name: &str, args: &Value) -> Result<String, String> {
        if args.as_obj().is_none() {
            return Err("MCP tool arguments must be a JSON object".into());
        }
        let params = obj([
            ("name", remote_name.into()),
            ("arguments", args.clone()),
        ]);
        let res = self.rpc_call("tools/call", params)?;
        let is_error = matches!(res.get("isError"), Some(Value::Bool(true)));
        let text = extract_tool_result_text(&res);
        if is_error {
            Err(if text.is_empty() {
                format!("MCP tool '{remote_name}' returned an error")
            } else {
                text
            })
        } else {
            Ok(text)
        }
    }
}

fn format_rpc_error(server: &str, method: &str, err_val: &Value) -> String {
    let code = err_val.get("code").and_then(Value::as_int);
    let msg = err_val
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unknown JSON-RPC error");
    match code {
        Some(c) => format!("MCP server '{server}' '{method}' error ({c}): {msg}"),
        None => format!("MCP server '{server}' '{method}' error: {msg}"),
    }
}

fn extract_tool_result_text(res: &Value) -> String {
    if let Some(items) = res.get("content").and_then(Value::as_arr) {
        let mut parts = Vec::new();
        for item in items {
            let kind = item.get("type").and_then(Value::as_str);
            if kind == Some("text") {
                if let Some(t) = item.get("text").and_then(Value::as_str) {
                    parts.push(t.to_string());
                    continue;
                }
            }
            parts.push(pjson::dumps(item));
        }
        if !parts.is_empty() {
            return parts.join("\n");
        }
    }
    pjson::dumps(res)
}

/// Registry of connected MCP stdio servers and their exposed `mcp__<server>__<tool>` tools.
#[derive(Default)]
pub struct McpManager {
    servers: BTreeMap<String, Arc<Mutex<McpClient>>>,
    tools: BTreeMap<String, McpToolInfo>,
}

impl McpManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_configs(
        configs: Vec<McpServerConfig>,
        cwd: &Path,
        secret_vars: &[String],
    ) -> Result<Self, String> {
        let mut mgr = Self::new();
        let mut seen_names = HashSet::new();
        for cfg in configs {
            validate_server_name(&cfg.name)?;
            if !seen_names.insert(cfg.name.clone()) {
                return Err(format!("duplicate MCP server name '{}'", cfg.name));
            }
            mgr.add_server(&cfg, cwd, secret_vars)?;
        }
        Ok(mgr)
    }

    pub fn from_map_and_extra(
        cfg: &BTreeMap<String, String>,
        extra: Vec<McpServerConfig>,
        cwd: &Path,
        secret_vars: &[String],
    ) -> Result<Self, String> {
        let mut configs = configs_from_map(cfg)?;
        configs.extend(extra);
        Self::from_configs(configs, cwd, secret_vars)
    }

    pub fn add_server(
        &mut self,
        cfg: &McpServerConfig,
        cwd: &Path,
        secret_vars: &[String],
    ) -> Result<(), String> {
        if self.servers.contains_key(&cfg.name) {
            return Err(format!("duplicate MCP server name '{}'", cfg.name));
        }
        let client = McpClient::spawn(cfg, cwd, secret_vars)?;
        self.add_client(client)
    }

    pub fn add_client(&mut self, client: McpClient) -> Result<(), String> {
        let server_name = client.server_name().to_string();
        if self.servers.contains_key(&server_name) {
            return Err(format!("duplicate MCP server name '{server_name}'"));
        }
        let client_tools = client.tools().to_vec();
        for info in client_tools {
            if let Some(existing) = self.tools.get(&info.exposed_name) {
                return Err(format!(
                    "MCP tool name collision for '{}' (existing: {}::{}, new: {}::{})",
                    info.exposed_name,
                    existing.server,
                    existing.remote_name,
                    info.server,
                    info.remote_name
                ));
            }
            self.tools.insert(info.exposed_name.clone(), info);
        }
        self.servers.insert(server_name, Arc::new(Mutex::new(client)));
        Ok(())
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    pub fn tools(&self) -> Vec<&McpToolInfo> {
        self.tools.values().collect()
    }

    pub fn tool_info(&self, exposed_name: &str) -> Option<&McpToolInfo> {
        self.tools.get(exposed_name)
    }

    pub fn policies(&self) -> BTreeMap<String, McpToolPolicy> {
        self.tools
            .iter()
            .map(|(name, info)| (name.clone(), info.policy))
            .collect()
    }

    pub fn call_tool(&self, exposed_name: &str, args: &Value) -> Result<String, String> {
        let info = self
            .tools
            .get(exposed_name)
            .ok_or_else(|| format!("unknown MCP tool '{exposed_name}'"))?;
        let client_arc = self
            .servers
            .get(&info.server)
            .ok_or_else(|| format!("MCP server '{}' is not connected", info.server))?;
        let mut client = client_arc
            .lock()
            .map_err(|_| format!("MCP server '{}' mutex poisoned", info.server))?;
        client.call_tool(&info.remote_name, args)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::io::BufWriter;
    use std::sync::Condvar;

    struct PipeState {
        buf: VecDeque<u8>,
        closed: bool,
    }

    struct PipeReader {
        state: Arc<(Mutex<PipeState>, Condvar)>,
    }

    struct PipeWriter {
        state: Arc<(Mutex<PipeState>, Condvar)>,
    }

    fn memory_pipe() -> (PipeReader, PipeWriter) {
        let state = Arc::new((
            Mutex::new(PipeState {
                buf: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        (
            PipeReader { state: Arc::clone(&state) },
            PipeWriter { state },
        )
    }

    impl Read for PipeReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let (lock, cvar) = &*self.state;
            let mut guard = lock.lock().unwrap();
            while guard.buf.is_empty() && !guard.closed {
                guard = cvar.wait(guard).unwrap();
            }
            if guard.buf.is_empty() {
                return Ok(0);
            }
            let n = out.len().min(guard.buf.len());
            for slot in out.iter_mut().take(n) {
                *slot = guard.buf.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    impl Write for PipeWriter {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let (lock, cvar) = &*self.state;
            let mut guard = lock.lock().unwrap();
            if guard.closed {
                return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe closed"));
            }
            guard.buf.extend(data);
            cvar.notify_all();
            Ok(data.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Drop for PipeWriter {
        fn drop(&mut self) {
            let (lock, cvar) = &*self.state;
            if let Ok(mut guard) = lock.lock() {
                guard.closed = true;
                cvar.notify_all();
            }
        }
    }

    #[test]
    fn config_parsing_and_double_underscore_rejection() {
        let mut cfg = BTreeMap::new();
        cfg.insert("mcp.fs.command".into(), "npx".into());
        cfg.insert("mcp.fs.args".into(), "-y;@modelcontextprotocol/server-filesystem;.".into());
        cfg.insert("mcp.fs.pass_env".into(), "HOME_DIR;EXTRA_OPT".into());
        cfg.insert("mcp.fs.auto_allow".into(), "true".into());
        cfg.insert("mcp.fs.read_only".into(), "true".into());
        cfg.insert("defaults.mode".into(), "workspace-write".into());

        let parsed = configs_from_map(&cfg).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "fs");
        assert_eq!(parsed[0].command, "npx");
        assert_eq!(parsed[0].args, vec!["-y", "@modelcontextprotocol/server-filesystem", "."]);
        assert_eq!(parsed[0].pass_env, vec!["HOME_DIR", "EXTRA_OPT"]);
        assert!(parsed[0].auto_allow);
        assert!(parsed[0].read_only);

        let mut bad = BTreeMap::new();
        bad.insert("mcp.bad__srv.command".into(), "echo".into());
        let err = configs_from_map(&bad).unwrap_err();
        assert!(err.contains("__"), "{err}");

        assert!(expose_tool_name("bad__srv", "ping").unwrap_err().contains("__"));
    }

    #[test]
    fn tool_name_truncation_to_64_chars_is_deterministic() {
        let long_tool = "very_long_remote_tool_name_that_definitely_exceeds_sixty_four_characters_total";
        let exposed_a = expose_tool_name("myserver", long_tool).unwrap();
        let exposed_b = expose_tool_name("myserver", long_tool).unwrap();
        assert_eq!(exposed_a, exposed_b);
        assert!(exposed_a.len() <= MAX_TOOL_NAME_LEN, "len={}", exposed_a.len());
        assert_eq!(exposed_a.len(), 64);
        assert!(exposed_a.starts_with("mcp__myserver__very_long_"));
        assert_eq!(exposed_a.as_bytes()[55], b'_');
        let full = format!("mcp__myserver__{long_tool}");
        let expected_hash = &crate::sha256::sha256_hex(full.as_bytes())[..8];
        assert!(exposed_a.ends_with(expected_hash), "{exposed_a} vs {expected_hash}");

        // Sanitization of invalid characters
        let sanitized = expose_tool_name("srv-1", "read.file/v2").unwrap();
        assert_eq!(sanitized, "mcp__srv-1__read_file_v2");
    }

    #[test]
    fn stub_pipe_handshake_notifications_tool_call_and_16mb_cap() {
        let (c_read, s_write) = memory_pipe();
        let (s_read, c_write) = memory_pipe();

        let server_thread = std::thread::spawn(move || {
            let mut reader = BufReader::new(s_read);
            let mut writer = BufWriter::new(s_write);
            let mut saw_initialized = false;

            loop {
                let mut line = String::new();
                let n = reader.read_line(&mut line).unwrap();
                if n == 0 {
                    break;
                }
                let req = pjson::parse(line.trim()).unwrap();
                let method = req.get("method").and_then(Value::as_str).unwrap_or("");
                let id = req.get("id").cloned();

                match method {
                    "initialize" => {
                        let resp = obj([
                            ("jsonrpc", "2.0".into()),
                            ("id", id.unwrap()),
                            (
                                "result",
                                obj([
                                    ("protocolVersion", MCP_PROTOCOL_VERSION.into()),
                                    ("capabilities", obj([("tools", obj([]))])),
                                ]),
                            ),
                        ]);
                        writeln!(writer, "{}", pjson::dumps(&resp)).unwrap();
                        writer.flush().unwrap();
                    }
                    "notifications/initialized" => {
                        assert!(id.is_none());
                        saw_initialized = true;
                    }
                    "tools/list" => {
                        assert!(saw_initialized);
                        // Interleave a server notification without `id` before the real response.
                        let notif = obj([
                            ("jsonrpc", "2.0".into()),
                            ("method", "notifications/tools/list_changed".into()),
                        ]);
                        writeln!(writer, "{}", pjson::dumps(&notif)).unwrap();
                        let resp = obj([
                            ("jsonrpc", "2.0".into()),
                            ("id", id.unwrap()),
                            (
                                "result",
                                obj([(
                                    "tools",
                                    Value::Arr(vec![obj([
                                        ("name", "echo".into()),
                                        ("description", "Echo text".into()),
                                        (
                                            "inputSchema",
                                            obj([
                                                ("type", "object".into()),
                                                ("properties", obj([("msg", obj([("type", "string".into())]))])),
                                            ]),
                                        ),
                                    ])]),
                                )]),
                            ),
                        ]);
                        writeln!(writer, "{}", pjson::dumps(&resp)).unwrap();
                        writer.flush().unwrap();
                    }
                    "tools/call" => {
                        let args = req.get("params").and_then(|p| p.get("arguments"));
                        let msg = args
                            .and_then(|a| a.get("msg"))
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        if msg == "oversize" {
                            // Emit > 16 MB line without waiting.
                            let huge = "x".repeat(MAX_MCP_LINE_BYTES + 32);
                            writeln!(writer, "{huge}").unwrap();
                            writer.flush().unwrap();
                            break;
                        }
                        let notif = obj([
                            ("jsonrpc", "2.0".into()),
                            ("method", "notifications/progress".into()),
                            ("params", obj([("progress", 50.into())])),
                        ]);
                        writeln!(writer, "{}", pjson::dumps(&notif)).unwrap();
                        let resp = obj([
                            ("jsonrpc", "2.0".into()),
                            ("id", id.unwrap()),
                            (
                                "result",
                                obj([
                                    (
                                        "content",
                                        Value::Arr(vec![obj([
                                            ("type", "text".into()),
                                            ("text", format!("echo:{msg}").into()),
                                        ])]),
                                    ),
                                    ("isError", Value::Bool(false)),
                                ]),
                            ),
                        ]);
                        writeln!(writer, "{}", pjson::dumps(&resp)).unwrap();
                        writer.flush().unwrap();
                    }
                    _ => {}
                }
            }
        });

        let client = McpClient::from_io(
            "stub",
            Box::new(BufReader::new(c_read)),
            Box::new(c_write),
            McpToolPolicy::default(),
        )
        .unwrap();
        assert_eq!(client.tools().len(), 1);
        assert_eq!(client.tools()[0].exposed_name, "mcp__stub__echo");

        let mut mgr = McpManager::new();
        mgr.add_client(client).unwrap();

        let out = mgr
            .call_tool("mcp__stub__echo", &obj([("msg", "hello".into())]))
            .unwrap();
        assert_eq!(out, "echo:hello");

        let cap_err = mgr
            .call_tool("mcp__stub__echo", &obj([("msg", "oversize".into())]))
            .unwrap_err();
        assert!(cap_err.contains("exceeded"), "{cap_err}");

        drop(mgr);
        server_thread.join().unwrap();
    }

    #[test]
    fn env_scrubbing_removes_secret_vars_even_with_pass_env() {
        let secret_name = "PERIDOT_MCP_TEST_SECRET_VAR";
        let pass_name = "PERIDOT_MCP_TEST_PASS_VAR";
        std::env::set_var(secret_name, "super-secret-value");
        std::env::set_var(pass_name, "allowed-value");

        let mut cmd = Command::new("dummy");
        configure_child_env(
            &mut cmd,
            &[secret_name.to_string(), pass_name.to_string()],
            &[secret_name.to_string()],
        );
        let envs: BTreeMap<String, Option<String>> = cmd
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|val| val.to_string_lossy().into_owned()),
                )
            })
            .collect();
        std::env::remove_var(secret_name);
        std::env::remove_var(pass_name);

        assert!(!envs.get(secret_name).is_some_and(Option::is_some));
        assert_eq!(envs.get(pass_name).and_then(|v| v.as_deref()), Some("allowed-value"));
    }
}
