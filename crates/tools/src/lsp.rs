// Engineered by uncoalesced
//! Optional, read-only Language Server Protocol (LSP) stdio adapter.
//!
//! Provides `lsp_definition`, `lsp_references`, and `lsp_diagnostics` over
//! `Content-Length` framed JSON-RPC 2.0 streams with Windows-safe `file:///`
//! URI normalization and secret-scrubbed subprocess spawning.

use pjson::{obj, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Hard cap on a single incoming or outgoing LSP JSON-RPC frame body (16 MB).
pub const MAX_LSP_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_LSP_HEADER_BYTES: usize = 64 * 1024;
const MAX_STDERR_BYTES: usize = 64 * 1024;
const SHUTDOWN_WAIT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspServerConfig {
    pub lang: String,
    pub command: String,
    pub args: Vec<String>,
    pub extensions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LspDiagnostic {
    pub line: i64,
    pub character: i64,
    pub severity: Option<i64>,
    pub message: String,
}

pub fn default_extensions(lang: &str) -> Vec<String> {
    let list: &[&str] = match lang.trim().to_ascii_lowercase().as_str() {
        "rust" => &["rs"],
        "typescript" => &["ts", "tsx", "js", "jsx", "mjs", "cjs"],
        "python" => &["py", "pyi"],
        "go" => &["go"],
        "c" => &["c", "h", "cpp", "hpp", "cc"],
        other if !other.is_empty() => return vec![other.to_string()],
        _ => &[],
    };
    list.iter().map(|s| (*s).to_string()).collect()
}

/// Parse `[lsp.<lang>]` flat config keys (`lsp.<lang>.command`, `lsp.<lang>.args`, `lsp.<lang>.extensions`).
pub fn parse_configs(cfg: &BTreeMap<String, String>) -> Vec<LspServerConfig> {
    #[derive(Default)]
    struct RawEntry {
        command: Option<String>,
        args: Option<String>,
        extensions: Option<String>,
    }

    let mut grouped: BTreeMap<String, RawEntry> = BTreeMap::new();
    for (k, v) in cfg {
        let Some(rest) = k.strip_prefix("lsp.") else {
            continue;
        };
        let Some((lang, field)) = rest.split_once('.') else {
            continue;
        };
        let lang = lang.trim();
        if lang.is_empty() {
            continue;
        }
        let entry = grouped.entry(lang.to_string()).or_default();
        match field.trim() {
            "command" => entry.command = Some(v.trim().to_string()),
            "args" => entry.args = Some(v.clone()),
            "extensions" => entry.extensions = Some(v.clone()),
            _ => {}
        }
    }

    let mut out = Vec::new();
    for (lang, raw) in grouped {
        let Some(command) = raw.command.filter(|c| !c.is_empty()) else {
            continue;
        };
        let args = raw
            .args
            .map(|s| {
                s.split(';')
                    .map(str::trim)
                    .filter(|a| !a.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let custom_exts: Vec<String> = raw
            .extensions
            .map(|s| {
                s.split(';')
                    .map(str::trim)
                    .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
                    .filter(|e| !e.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        let extensions = if custom_exts.is_empty() {
            default_extensions(&lang)
        } else {
            custom_exts
        };
        out.push(LspServerConfig {
            lang,
            command,
            args,
            extensions,
        });
    }
    out
}

fn is_executable_file(path: &Path) -> bool {
    #[cfg(windows)]
    {
        fs::metadata(path).is_ok_and(|m| m.is_file())
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0))
    }
}

/// Resolve `cmd` either as an explicit path or via `PATH` (honoring `PATHEXT` on Windows).
pub fn resolve_executable(cmd: &str) -> Option<PathBuf> {
    resolve_executable_in(cmd, std::env::var_os("PATH").as_deref())
}

pub fn resolve_executable_in(cmd: &str, path_env: Option<&OsStr>) -> Option<PathBuf> {
    let trimmed = cmd.trim();
    if trimmed.is_empty() {
        return None;
    }

    #[cfg(windows)]
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();

    let has_sep = trimmed.contains('/') || trimmed.contains('\\') || trimmed.as_bytes().get(1) == Some(&b':');
    if has_sep {
        let direct = PathBuf::from(trimmed);
        if is_executable_file(&direct) {
            return Some(direct);
        }
        #[cfg(windows)]
        if direct.extension().is_none() {
            for ext in &exts {
                let candidate = PathBuf::from(format!("{trimmed}{ext}"));
                if is_executable_file(&candidate) {
                    return Some(candidate);
                }
            }
        }
        return None;
    }

    let path_val = path_env?;
    for dir in std::env::split_paths(path_val) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let direct = dir.join(trimmed);
        if is_executable_file(&direct) {
            return Some(direct);
        }
        #[cfg(windows)]
        for ext in &exts {
            let candidate = dir.join(format!("{trimmed}{ext}"));
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// True when at least one configured LSP server binary resolves on `PATH` (or explicit path).
pub fn has_available_server(configs: &[LspServerConfig]) -> bool {
    configs.iter().any(|c| resolve_executable(&c.command).is_some())
}

fn percent_encode_path(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for &b in s.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push('%');
            let hi = (b >> 4) & 0xf;
            let lo = b & 0xf;
            out.push(char::from_digit(hi as u32, 16).unwrap_or('0').to_ascii_uppercase());
            out.push(char::from_digit(lo as u32, 16).unwrap_or('0').to_ascii_uppercase());
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let h1 = (b[i + 1] as char).to_digit(16);
            let h2 = (b[i + 2] as char).to_digit(16);
            if let (Some(hi), Some(lo)) = (h1, h2) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Convert a filesystem path to a Windows-safe `file:///` URI with percent-encoding.
pub fn path_to_file_uri(path: &Path) -> String {
    let shown = crate::show(path).replace('\\', "/");
    let bytes = shown.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = bytes[0] as char;
        return format!("file:///{drive}:{}", percent_encode_path(&shown[2..]));
    }
    if shown.starts_with("//") {
        return format!("file:{}", percent_encode_path(&shown));
    }
    if shown.starts_with('/') {
        return format!("file://{}", percent_encode_path(&shown));
    }
    format!("file:///{}", percent_encode_path(&shown))
}

/// Convert a `file://` URI back into a normalized forward-slash filesystem path.
pub fn file_uri_to_path(uri: &str) -> String {
    let rest = if uri
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
    {
        &uri[7..]
    } else {
        return percent_decode(uri);
    };

    let raw_path = if rest
        .get(..10)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("localhost/"))
    {
        &rest[9..]
    } else if rest.starts_with('/') {
        rest
    } else {
        // UNC host/share: file://server/share -> //server/share
        return format!("//{}", percent_decode(rest));
    };

    let decoded = percent_decode(raw_path);
    let b = decoded.as_bytes();
    if b.len() >= 3 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' && (b.len() == 3 || b[3] == b'/') {
        decoded[1..].to_string()
    } else {
        decoded
    }
}

fn diag_key(uri: &str) -> String {
    let p = file_uri_to_path(uri).replace('\\', "/");
    #[cfg(windows)]
    {
        p.to_ascii_lowercase()
    }
    #[cfg(not(windows))]
    {
        p
    }
}

fn extension_to_language_id(path: &Path, fallback_lang: &str) -> String {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("rs") => "rust".into(),
        Some("ts") => "typescript".into(),
        Some("tsx") => "typescriptreact".into(),
        Some("js" | "mjs" | "cjs") => "javascript".into(),
        Some("jsx") => "javascriptreact".into(),
        Some("py" | "pyi") => "python".into(),
        Some("go") => "go".into(),
        Some("c" | "h") => "c".into(),
        Some("cpp" | "hpp" | "cc") => "cpp".into(),
        _ => fallback_lang.to_string(),
    }
}

fn format_display_path(root: &Path, fs_path: &str) -> String {
    let clean_fs = fs_path.replace('\\', "/");
    let clean_root = crate::show(root).replace('\\', "/");
    let root_trimmed = clean_root.trim_end_matches('/');
    if root_trimmed.is_empty() {
        return clean_fs;
    }
    #[cfg(windows)]
    let matches_root = clean_fs
        .get(..root_trimmed.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(root_trimmed));
    #[cfg(not(windows))]
    let matches_root = clean_fs.starts_with(root_trimmed);

    if matches_root {
        let rest = &clean_fs[root_trimmed.len()..];
        if rest.is_empty() {
            return ".".into();
        }
        if let Some(rel) = rest.strip_prefix('/') {
            return if rel.is_empty() { ".".into() } else { rel.to_string() };
        }
    }
    clean_fs
}

/// `Content-Length: N\r\n\r\n<utf8-json>` stdio transport for LSP JSON-RPC 2.0.
pub struct LspTransport<R: Read, W: Write> {
    reader: BufReader<R>,
    writer: W,
}

impl<R: Read, W: Write> LspTransport<R, W> {
    pub fn new(reader: R, writer: W) -> Self {
        Self {
            reader: BufReader::new(reader),
            writer,
        }
    }

    pub fn send_json(&mut self, msg: &Value) -> Result<(), String> {
        let body = pjson::dumps(msg);
        let bytes = body.as_bytes();
        if bytes.len() > MAX_LSP_FRAME_BYTES {
            return Err(format!(
                "outgoing LSP frame size {} exceeds {MAX_LSP_FRAME_BYTES} byte cap",
                bytes.len()
            ));
        }
        let header = format!("Content-Length: {}\r\n\r\n", bytes.len());
        self.writer
            .write_all(header.as_bytes())
            .and_then(|_| self.writer.write_all(bytes))
            .and_then(|_| self.writer.flush())
            .map_err(|e| format!("LSP write error: {e}"))
    }

    pub fn read_json(&mut self) -> Result<Value, String> {
        let mut content_length: Option<usize> = None;
        let mut any_header = false;
        let mut header_bytes = 0usize;

        loop {
            let mut line_buf = Vec::new();
            let n = self
                .reader
                .read_until(b'\n', &mut line_buf)
                .map_err(|e| format!("LSP header read error: {e}"))?;
            if n == 0 {
                if !any_header {
                    return Err("LSP server closed stdout (EOF)".into());
                }
                return Err("LSP server closed stdout mid-header".into());
            }
            any_header = true;
            header_bytes = header_bytes.saturating_add(n);
            if header_bytes > MAX_LSP_HEADER_BYTES {
                return Err(format!("LSP headers exceed {MAX_LSP_HEADER_BYTES} byte cap"));
            }
            let line = String::from_utf8_lossy(&line_buf);
            let trimmed = line.trim_end_matches(&['\r', '\n'][..]);
            if trimmed.is_empty() {
                break;
            }
            if let Some((name, val)) = trimmed.split_once(':') {
                if name.trim().eq_ignore_ascii_case("content-length") {
                    let len = val
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| format!("invalid Content-Length header: '{}'", val.trim()))?;
                    if len > MAX_LSP_FRAME_BYTES {
                        return Err(format!(
                            "LSP frame size {len} exceeds {MAX_LSP_FRAME_BYTES} byte cap"
                        ));
                    }
                    content_length = Some(len);
                }
            }
        }

        let len = content_length.ok_or_else(|| "LSP message missing Content-Length header".to_string())?;
        if len > MAX_LSP_FRAME_BYTES {
            return Err(format!(
                "LSP frame size {len} exceeds {MAX_LSP_FRAME_BYTES} byte cap"
            ));
        }
        let mut body = vec![0u8; len];
        self.reader
            .read_exact(&mut body)
            .map_err(|e| format!("LSP body read error: {e}"))?;
        let text = String::from_utf8(body).map_err(|e| format!("LSP body is not valid UTF-8: {e}"))?;
        pjson::parse(&text).map_err(|e| format!("LSP JSON parse error: {e}"))
    }
}

struct SpawnedChild {
    child: Child,
    stderr_buf: Arc<Mutex<Vec<u8>>>,
}

fn spawn_scrubbed_child(
    exe: &Path,
    args: &[String],
    root: &Path,
    secret_vars: &[String],
) -> Result<SpawnedChild, String> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for var in secret_vars {
        cmd.env_remove(var);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn LSP server '{}': {e}", crate::show(exe)))?;
    let stderr_buf = Arc::new(Mutex::new(Vec::new()));
    if let Some(mut stderr) = child.stderr.take() {
        let buf_ref = Arc::clone(&stderr_buf);
        std::thread::spawn(move || {
            let mut chunk = [0u8; 4096];
            loop {
                match stderr.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        if let Ok(mut guard) = buf_ref.lock() {
                            let avail = MAX_STDERR_BYTES.saturating_sub(guard.len());
                            if avail > 0 {
                                guard.extend_from_slice(&chunk[..n.min(avail)]);
                            }
                        }
                    }
                }
            }
        });
    }
    Ok(SpawnedChild { child, stderr_buf })
}

pub struct LspClient {
    transport: LspTransport<Box<dyn Read + Send>, Box<dyn Write + Send>>,
    child: Option<Child>,
    stderr_buf: Option<Arc<Mutex<Vec<u8>>>>,
    next_id: i64,
    opened_uris: HashSet<String>,
    diagnostics: HashMap<String, Vec<LspDiagnostic>>,
    root: PathBuf,
    lang: String,
    initialized: bool,
}

impl LspClient {
    /// Spawn a language server process, scrub `secret_vars`, and complete `initialize` / `initialized`.
    pub fn spawn(
        config: &LspServerConfig,
        root: &Path,
        secret_vars: &[String],
    ) -> Result<Self, String> {
        let exe = resolve_executable(&config.command)
            .ok_or_else(|| format!("LSP executable '{}' not found on PATH", config.command))?;
        let mut spawned = spawn_scrubbed_child(&exe, &config.args, root, secret_vars)?;
        let stdin = spawned
            .child
            .stdin
            .take()
            .ok_or_else(|| "LSP child stdin unavailable".to_string())?;
        let stdout = spawned
            .child
            .stdout
            .take()
            .ok_or_else(|| "LSP child stdout unavailable".to_string())?;

        let mut client = Self {
            transport: LspTransport::new(Box::new(stdout), Box::new(stdin)),
            child: Some(spawned.child),
            stderr_buf: Some(spawned.stderr_buf),
            next_id: 1,
            opened_uris: HashSet::new(),
            diagnostics: HashMap::new(),
            root: root.to_path_buf(),
            lang: config.lang.clone(),
            initialized: false,
        };
        if let Err(e) = client.initialize() {
            let tail = client.stderr_tail();
            return Err(if tail.is_empty() {
                e
            } else {
                format!("{e} (stderr: {tail})")
            });
        }
        Ok(client)
    }

    /// Build an `LspClient` over arbitrary `Read` / `Write` streams and complete `initialize` / `initialized`.
    pub fn from_streams<R, W>(reader: R, writer: W, root: &Path, lang: &str) -> Result<Self, String>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let mut client = Self {
            transport: LspTransport::new(Box::new(reader), Box::new(writer)),
            child: None,
            stderr_buf: None,
            next_id: 1,
            opened_uris: HashSet::new(),
            diagnostics: HashMap::new(),
            root: root.to_path_buf(),
            lang: lang.to_string(),
            initialized: false,
        };
        client.initialize()?;
        Ok(client)
    }

    fn stderr_tail(&self) -> String {
        let Some(ref buf) = self.stderr_buf else {
            return String::new();
        };
        let Ok(guard) = buf.lock() else {
            return String::new();
        };
        let s = String::from_utf8_lossy(&guard);
        let trimmed = s.trim();
        let count = trimmed.chars().count();
        if count > 400 {
            trimmed.chars().skip(count - 400).collect()
        } else {
            trimmed.to_string()
        }
    }

    fn notify(&mut self, method: &str, params: Value) -> Result<(), String> {
        let msg = obj([
            ("jsonrpc", "2.0".into()),
            ("method", method.into()),
            ("params", params),
        ]);
        self.transport.send_json(&msg)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let req = obj([
            ("jsonrpc", "2.0".into()),
            ("id", Value::Int(id)),
            ("method", method.into()),
            ("params", params),
        ]);
        self.transport.send_json(&req)?;
        loop {
            let msg = self.transport.read_json()?;
            if let Some(m) = msg.get("method").and_then(|v| v.as_str()) {
                if m == "textDocument/publishDiagnostics" {
                    if let Some(p) = msg.get("params") {
                        self.ingest_publish_diagnostics(p);
                    }
                }
                continue;
            }
            if msg.get("id").and_then(|v| v.as_int()) == Some(id) {
                if let Some(err) = msg.get("error").filter(|v| !matches!(v, Value::Null)) {
                    let code = err.get("code").and_then(|v| v.as_int()).unwrap_or(-1);
                    let message = err
                        .get("message")
                        .and_then(|v| v.as_str())
                        .unwrap_or("unknown LSP error");
                    return Err(format!("LSP error ({code}): {message}"));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    fn initialize(&mut self) -> Result<(), String> {
        let params = obj([
            ("processId", Value::Int(std::process::id() as i64)),
            ("rootUri", path_to_file_uri(&self.root).into()),
            ("capabilities", obj([])),
        ]);
        self.request("initialize", params)?;
        self.notify("initialized", obj([]))?;
        self.initialized = true;
        Ok(())
    }

    fn ingest_publish_diagnostics(&mut self, params: &Value) {
        let Some(uri) = params.get("uri").and_then(|v| v.as_str()) else {
            return;
        };
        let mut parsed = Vec::new();
        if let Some(items) = params.get("diagnostics").and_then(|v| v.as_arr()) {
            for item in items {
                let start = item.get("range").and_then(|r| r.get("start"));
                let line = start.and_then(|s| s.get("line")).and_then(|v| v.as_int()).unwrap_or(0);
                let character = start
                    .and_then(|s| s.get("character"))
                    .and_then(|v| v.as_int())
                    .unwrap_or(0);
                let severity = item.get("severity").and_then(|v| v.as_int());
                let message = item
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .trim()
                    .to_string();
                parsed.push(LspDiagnostic {
                    line,
                    character,
                    severity,
                    message,
                });
            }
        }
        self.diagnostics.insert(diag_key(uri), parsed);
    }

    fn ensure_opened(&mut self, path: &Path) -> Result<String, String> {
        let uri = path_to_file_uri(path);
        let key = diag_key(&uri);
        if self.opened_uris.contains(&key) {
            return Ok(uri);
        }
        let text = fs::read_to_string(path).map_err(|e| format!("{}: {e}", crate::show(path)))?;
        let lang_id = extension_to_language_id(path, &self.lang);
        let params = obj([(
            "textDocument",
            obj([
                ("uri", uri.as_str().into()),
                ("languageId", lang_id.into()),
                ("version", Value::Int(1)),
                ("text", text.into()),
            ]),
        )]);
        self.notify("textDocument/didOpen", params)?;
        self.opened_uris.insert(key);
        Ok(uri)
    }

    fn format_locations(&self, result: &Value, empty_msg: &str) -> String {
        let mut lines = Vec::new();
        let mut push_loc = |item: &Value| {
            let (uri, start) = if let Some(u) = item.get("uri").and_then(|v| v.as_str()) {
                (u, item.get("range").and_then(|r| r.get("start")))
            } else if let Some(u) = item.get("targetUri").and_then(|v| v.as_str()) {
                let range = item
                    .get("targetSelectionRange")
                    .or_else(|| item.get("targetRange"));
                (u, range.and_then(|r| r.get("start")))
            } else {
                return;
            };
            let line0 = start.and_then(|s| s.get("line")).and_then(|v| v.as_int()).unwrap_or(0);
            let char0 = start
                .and_then(|s| s.get("character"))
                .and_then(|v| v.as_int())
                .unwrap_or(0);
            let fs_path = file_uri_to_path(uri);
            let shown = format_display_path(&self.root, &fs_path);
            lines.push(format!("{shown}:{}:{}", line0.saturating_add(1), char0.saturating_add(1)));
        };

        if let Some(arr) = result.as_arr() {
            for item in arr {
                push_loc(item);
            }
        } else if result.as_obj().is_some() {
            push_loc(result);
        }

        if lines.is_empty() {
            empty_msg.to_string()
        } else {
            lines.join("\n")
        }
    }

    /// Query `textDocument/definition` with 1-based `line` and `character`.
    pub fn definition(&mut self, path: &Path, line_1: i64, char_1: i64) -> Result<String, String> {
        let uri = self.ensure_opened(path)?;
        let line0 = line_1.max(1) - 1;
        let char0 = char_1.max(1) - 1;
        let params = obj([
            ("textDocument", obj([("uri", uri.into())])),
            (
                "position",
                obj([("line", Value::Int(line0)), ("character", Value::Int(char0))]),
            ),
        ]);
        let res = self.request("textDocument/definition", params)?;
        Ok(self.format_locations(&res, "no definition found"))
    }

    /// Query `textDocument/references` with 1-based `line` and `character`.
    pub fn references(&mut self, path: &Path, line_1: i64, char_1: i64) -> Result<String, String> {
        let uri = self.ensure_opened(path)?;
        let line0 = line_1.max(1) - 1;
        let char0 = char_1.max(1) - 1;
        let params = obj([
            ("textDocument", obj([("uri", uri.into())])),
            (
                "position",
                obj([("line", Value::Int(line0)), ("character", Value::Int(char0))]),
            ),
            ("context", obj([("includeDeclaration", Value::Bool(true))])),
        ]);
        let res = self.request("textDocument/references", params)?;
        Ok(self.format_locations(&res, "no references found"))
    }

    /// Ensure `didOpen` was sent for `path` and format any stored `publishDiagnostics` entries.
    pub fn diagnostics(&mut self, path: &Path) -> Result<String, String> {
        let uri = self.ensure_opened(path)?;
        let key = diag_key(&uri);
        let Some(items) = self.diagnostics.get(&key) else {
            return Ok("no diagnostics".into());
        };
        if items.is_empty() {
            return Ok("no diagnostics".into());
        }
        let fs_path = file_uri_to_path(&uri);
        let shown = format_display_path(&self.root, &fs_path);
        let lines: Vec<String> = items
            .iter()
            .map(|d| {
                let sev = match d.severity {
                    Some(1) => "error",
                    Some(2) => "warning",
                    Some(3) => "info",
                    Some(4) => "hint",
                    _ => "diagnostic",
                };
                format!(
                    "{shown}:{}:{} [{sev}] {}",
                    d.line.saturating_add(1),
                    d.character.saturating_add(1),
                    d.message
                )
            })
            .collect();
        Ok(lines.join("\n"))
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        if self.initialized {
            let shutdown_id = self.next_id;
            self.next_id += 1;
            let _ = self.transport.send_json(&obj([
                ("jsonrpc", "2.0".into()),
                ("id", Value::Int(shutdown_id)),
                ("method", "shutdown".into()),
                ("params", Value::Null),
            ]));
            let _ = self.transport.send_json(&obj([
                ("jsonrpc", "2.0".into()),
                ("method", "exit".into()),
            ]));
        }
        if let Some(mut child) = self.child.take() {
            let start = Instant::now();
            let exited = loop {
                match child.try_wait() {
                    Ok(Some(_)) => break true,
                    Ok(None) if start.elapsed() < SHUTDOWN_WAIT_TIMEOUT => {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                    _ => break false,
                }
            };
            if !exited {
                crate::kill_process_tree(&mut child);
            }
        }
    }
}

/// Manages active LSP server clients routed by file extension and workspace root.
pub struct LspManager {
    configs: Vec<LspServerConfig>,
    secret_vars: Vec<String>,
    clients: BTreeMap<(String, PathBuf), LspClient>,
}

impl LspManager {
    pub fn new(configs: Vec<LspServerConfig>, secret_vars: Vec<String>) -> Self {
        Self {
            configs,
            secret_vars,
            clients: BTreeMap::new(),
        }
    }

    pub fn from_config(cfg: &BTreeMap<String, String>, secret_vars: Vec<String>) -> Self {
        Self::new(parse_configs(cfg), secret_vars)
    }

    fn config_for_path(&self, path: &Path) -> Option<&LspServerConfig> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())?;
        self.configs
            .iter()
            .find(|c| c.extensions.iter().any(|e| e == &ext) && resolve_executable(&c.command).is_some())
            .or_else(|| {
                self.configs
                    .iter()
                    .find(|c| c.extensions.iter().any(|e| e == &ext))
            })
    }

    pub fn handle_tool(
        &mut self,
        root: &Path,
        tool_name: &str,
        args: &Value,
        resolved_path: &Path,
    ) -> Result<String, String> {
        let cfg = self
            .config_for_path(resolved_path)
            .cloned()
            .ok_or_else(|| format!("no LSP server configured for '{}'", crate::show(resolved_path)))?;
        let key = (cfg.lang.clone(), root.to_path_buf());
        if !self.clients.contains_key(&key) {
            let client = LspClient::spawn(&cfg, root, &self.secret_vars)?;
            self.clients.insert(key.clone(), client);
        }

        let res = {
            let client = self
                .clients
                .get_mut(&key)
                .ok_or_else(|| "LSP client disappeared".to_string())?;
            match tool_name {
                "lsp_definition" => {
                    let line = args
                        .get("line")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| "missing integer argument 'line'".to_string())?;
                    let character = args
                        .get("character")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| "missing integer argument 'character'".to_string())?;
                    client.definition(resolved_path, line, character)
                }
                "lsp_references" => {
                    let line = args
                        .get("line")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| "missing integer argument 'line'".to_string())?;
                    let character = args
                        .get("character")
                        .and_then(|v| v.as_int())
                        .ok_or_else(|| "missing integer argument 'character'".to_string())?;
                    client.references(resolved_path, line, character)
                }
                "lsp_diagnostics" => client.diagnostics(resolved_path),
                other => Err(format!("unknown LSP tool '{other}'")),
            }
        };

        if res.is_err() {
            // Drop potentially broken/EOF client so subsequent calls can respawn cleanly.
            if let Some(c) = self.clients.get_mut(&key) {
                if let Some(ref mut child) = c.child {
                    if child.try_wait().ok().flatten().is_some() {
                        self.clients.remove(&key);
                    }
                }
            }
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Condvar;

    struct PipeBuf {
        queue: VecDeque<u8>,
        closed: bool,
    }

    #[derive(Clone)]
    struct PipeEnd {
        inner: Arc<(Mutex<PipeBuf>, Condvar)>,
    }

    fn memory_pipe() -> (PipeEnd, PipeEnd) {
        let state = Arc::new((
            Mutex::new(PipeBuf {
                queue: VecDeque::new(),
                closed: false,
            }),
            Condvar::new(),
        ));
        (
            PipeEnd {
                inner: Arc::clone(&state),
            },
            PipeEnd { inner: state },
        )
    }

    struct PipeWriter(PipeEnd);
    impl Write for PipeWriter {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            let (lock, cvar) = &*self.0.inner;
            let mut guard = lock.lock().unwrap();
            if guard.closed {
                return Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "pipe closed"));
            }
            guard.queue.extend(buf.iter().copied());
            cvar.notify_all();
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    impl Drop for PipeWriter {
        fn drop(&mut self) {
            let (lock, cvar) = &*self.0.inner;
            let mut guard = lock.lock().unwrap();
            guard.closed = true;
            cvar.notify_all();
        }
    }

    struct PipeReader(PipeEnd);
    impl Read for PipeReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let (lock, cvar) = &*self.0.inner;
            let mut guard = lock.lock().unwrap();
            while guard.queue.is_empty() && !guard.closed {
                guard = cvar.wait(guard).unwrap();
            }
            if guard.queue.is_empty() {
                return Ok(0);
            }
            let n = buf.len().min(guard.queue.len());
            for slot in buf.iter_mut().take(n) {
                *slot = guard.queue.pop_front().unwrap();
            }
            Ok(n)
        }
    }

    #[test]
    fn windows_and_posix_uri_normalization_round_trip() {
        let win_path = Path::new(r"E:\Peridot CLI\src\main.rs");
        let win_uri = path_to_file_uri(win_path);
        assert_eq!(win_uri, "file:///E:/Peridot%20CLI/src/main.rs");
        assert_eq!(file_uri_to_path(&win_uri), "E:/Peridot CLI/src/main.rs");
        assert_eq!(
            file_uri_to_path("file:///E%3A/Peridot%20CLI/src/main.rs"),
            "E:/Peridot CLI/src/main.rs"
        );
        assert_eq!(
            file_uri_to_path("file://localhost/E:/Peridot%20CLI/src/main.rs"),
            "E:/Peridot CLI/src/main.rs"
        );

        let posix_uri = "file:///home/user/my%20project/lib.rs";
        assert_eq!(file_uri_to_path(posix_uri), "/home/user/my project/lib.rs");
        #[cfg(not(windows))]
        {
            assert_eq!(
                path_to_file_uri(Path::new("/home/user/my project/lib.rs")),
                posix_uri
            );
        }
    }

    #[test]
    fn framing_enforces_16mb_cap_and_case_insensitive_headers() {
        let over_cap = format!("Content-Length: {}\r\n\r\n{{}}", MAX_LSP_FRAME_BYTES + 1);
        let mut t_over = LspTransport::new(over_cap.as_bytes(), Vec::<u8>::new());
        let err = t_over.read_json().unwrap_err();
        assert!(err.contains("exceeds"), "{err}");

        let payload = r#"{"ok":true}"#;
        let valid = format!(
            "content-length: {}\r\nContent-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{payload}",
            payload.len()
        );
        let mut t_ok = LspTransport::new(valid.as_bytes(), Vec::<u8>::new());
        let parsed = t_ok.read_json().unwrap();
        assert_eq!(parsed.get("ok"), Some(&Value::Bool(true)));

        let missing_len = "Content-Type: text/plain\r\n\r\n{}";
        let mut t_missing = LspTransport::new(missing_len.as_bytes(), Vec::<u8>::new());
        assert!(t_missing.read_json().unwrap_err().contains("Content-Length"));
    }

    #[test]
    fn config_parsing_and_executable_availability() {
        let mut cfg = BTreeMap::new();
        cfg.insert("lsp.rust.command".into(), "nonexistent-lsp-xyz".into());
        cfg.insert("lsp.rust.args".into(), "--stdio;--log;info".into());
        cfg.insert("lsp.typescript.command".into(), "typescript-language-server".into());
        cfg.insert("lsp.python.command".into(), "pyright-langserver".into());
        cfg.insert("lsp.python.extensions".into(), "py".into());

        let parsed = parse_configs(&cfg);
        assert_eq!(parsed.len(), 3);
        let py = parsed.iter().find(|c| c.lang == "python").unwrap();
        assert_eq!(py.extensions, vec!["py"]);
        let rs = parsed.iter().find(|c| c.lang == "rust").unwrap();
        assert_eq!(rs.args, vec!["--stdio", "--log", "info"]);
        assert_eq!(rs.extensions, vec!["rs"]);
        let ts = parsed.iter().find(|c| c.lang == "typescript").unwrap();
        assert_eq!(ts.extensions, vec!["ts", "tsx", "js", "jsx", "mjs", "cjs"]);

        assert!(resolve_executable("nonexistent-lsp-xyz-999").is_none());
        assert!(!has_available_server(&[rs.clone()]));

        // Verify resolve_executable_in finds an explicit scratch executable.
        let dir = crate::test_scratch_dir("lsp_exec_check");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let bin_path = dir.join("fake-lsp.exe");
        #[cfg(not(windows))]
        let bin_path = dir.join("fake-lsp");
        fs::write(&bin_path, b"stub").unwrap();
        #[cfg(not(windows))]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&bin_path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let found = resolve_executable_in("fake-lsp", Some(dir.as_os_str())).unwrap();
        #[cfg(windows)]
        assert!(crate::show(&found).eq_ignore_ascii_case(&crate::show(&bin_path)));
        #[cfg(not(windows))]
        assert_eq!(found, bin_path);
    }

    #[test]
    fn stub_lsp_server_interleaved_diagnostics_definition_and_references() {
        let root = crate::test_scratch_dir("lsp_stub_server");
        let _ = fs::remove_dir_all(&root);
        let src_dir = root.join("src");
        fs::create_dir_all(&src_dir).unwrap();
        let main_rs = src_dir.join("main.rs");
        fs::write(&main_rs, "fn target() {}\nfn main() {\n    target();\n}\n").unwrap();
        let canon_root = fs::canonicalize(&root).unwrap();
        let canon_main = fs::canonicalize(&main_rs).unwrap();
        let expected_uri = path_to_file_uri(&canon_main);

        let (c2s_r, c2s_w) = memory_pipe();
        let (s2c_r, s2c_w) = memory_pipe();

        let server_uri = expected_uri.clone();
        let server_thread = std::thread::spawn(move || {
            let mut srv = LspTransport::new(PipeReader(c2s_r), PipeWriter(s2c_w));
            let mut saw_did_open = false;
            let mut saw_shutdown = false;
            let mut saw_exit = false;

            while let Ok(msg) = srv.read_json() {
                let method = msg.get("method").and_then(|v| v.as_str()).unwrap_or("");
                let id = msg.get("id").cloned();
                match method {
                    "initialize" => {
                        let resp = obj([
                            ("jsonrpc", "2.0".into()),
                            ("id", id.unwrap()),
                            ("result", obj([("capabilities", obj([]))])),
                        ]);
                        srv.send_json(&resp).unwrap();
                    }
                    "initialized" => {}
                    "textDocument/didOpen" => {
                        let td = msg.get("params").and_then(|p| p.get("textDocument")).unwrap();
                        assert_eq!(td.get("uri").and_then(|v| v.as_str()), Some(server_uri.as_str()));
                        assert_eq!(td.get("languageId").and_then(|v| v.as_str()), Some("rust"));
                        assert_eq!(td.get("version").and_then(|v| v.as_int()), Some(1));
                        saw_did_open = true;
                    }
                    "textDocument/definition" => {
                        // Send interleaved publishDiagnostics notification BEFORE definition response!
                        let diag = obj([
                            ("jsonrpc", "2.0".into()),
                            ("method", "textDocument/publishDiagnostics".into()),
                            (
                                "params",
                                obj([
                                    ("uri", server_uri.as_str().into()),
                                    (
                                        "diagnostics",
                                        Value::Arr(vec![obj([
                                            (
                                                "range",
                                                obj([(
                                                    "start",
                                                    obj([("line", Value::Int(2)), ("character", Value::Int(4))]),
                                                )]),
                                            ),
                                            ("severity", Value::Int(1)),
                                            ("message", "cannot find value `missing`".into()),
                                        ])]),
                                    ),
                                ]),
                            ),
                        ]);
                        srv.send_json(&diag).unwrap();

                        // Also send an unrelated notification to confirm graceful skipping.
                        let log_msg = obj([
                            ("jsonrpc", "2.0".into()),
                            ("method", "window/logMessage".into()),
                            ("params", obj([("type", Value::Int(3)), ("message", "indexing".into())])),
                        ]);
                        srv.send_json(&log_msg).unwrap();

                        let resp = obj([
                            ("jsonrpc", "2.0".into()),
                            ("id", id.unwrap()),
                            (
                                "result",
                                Value::Arr(vec![obj([
                                    ("uri", server_uri.as_str().into()),
                                    (
                                        "range",
                                        obj([(
                                            "start",
                                            obj([("line", Value::Int(0)), ("character", Value::Int(3))]),
                                        )]),
                                    ),
                                ])]),
                            ),
                        ]);
                        srv.send_json(&resp).unwrap();
                    }
                    "textDocument/references" => {
                        let resp = obj([
                            ("jsonrpc", "2.0".into()),
                            ("id", id.unwrap()),
                            (
                                "result",
                                Value::Arr(vec![
                                    obj([
                                        ("uri", server_uri.as_str().into()),
                                        (
                                            "range",
                                            obj([(
                                                "start",
                                                obj([("line", Value::Int(0)), ("character", Value::Int(3))]),
                                            )]),
                                        ),
                                    ]),
                                    obj([
                                        ("uri", server_uri.as_str().into()),
                                        (
                                            "range",
                                            obj([(
                                                "start",
                                                obj([("line", Value::Int(2)), ("character", Value::Int(4))]),
                                            )]),
                                        ),
                                    ]),
                                ]),
                            ),
                        ]);
                        srv.send_json(&resp).unwrap();
                    }
                    "shutdown" => {
                        saw_shutdown = true;
                        let resp = obj([
                            ("jsonrpc", "2.0".into()),
                            ("id", id.unwrap()),
                            ("result", Value::Null),
                        ]);
                        let _ = srv.send_json(&resp);
                    }
                    "exit" => {
                        saw_exit = true;
                        break;
                    }
                    _ => {}
                }
            }
            (saw_did_open, saw_shutdown, saw_exit)
        });

        {
            let mut client =
                LspClient::from_streams(PipeReader(s2c_r), PipeWriter(c2s_w), &canon_root, "rust").unwrap();

            let def = client.definition(&canon_main, 3, 5).unwrap();
            assert_eq!(def, "src/main.rs:1:4");

            let diags = client.diagnostics(&canon_main).unwrap();
            assert_eq!(diags, "src/main.rs:3:5 [error] cannot find value `missing`");

            let refs = client.references(&canon_main, 1, 4).unwrap();
            assert_eq!(refs, "src/main.rs:1:4\nsrc/main.rs:3:5");
        }

        let (saw_did_open, saw_shutdown, saw_exit) = server_thread.join().unwrap();
        assert!(saw_did_open);
        assert!(saw_shutdown);
        assert!(saw_exit);
    }

    #[test]
    fn child_spawn_scrubs_secrets_drains_stderr_and_kills_on_drop() {
        let root = crate::test_scratch_dir("lsp_child_scrub");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();

        std::env::set_var("PERIDOT_LSP_TEST_SECRET", "top-secret-lsp-token");
        #[cfg(windows)]
        let (exe, args) = (
            PathBuf::from("cmd"),
            vec![
                "/C".to_string(),
                "echo [%PERIDOT_LSP_TEST_SECRET%] 1>&2 & ping -n 5 127.0.0.1 >NUL".to_string(),
            ],
        );
        #[cfg(not(windows))]
        let (exe, args) = (
            PathBuf::from("sh"),
            vec![
                "-c".to_string(),
                "echo \"[$PERIDOT_LSP_TEST_SECRET]\" >&2; sleep 5".to_string(),
            ],
        );
        let secrets = vec!["PERIDOT_LSP_TEST_SECRET".to_string()];
        let mut spawned = spawn_scrubbed_child(&exe, &args, &root, &secrets).unwrap();
        std::env::remove_var("PERIDOT_LSP_TEST_SECRET");

        // Give child a moment to emit stderr before killing.
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            if spawned.stderr_buf.lock().unwrap().contains(&b'\n') || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        crate::kill_process_tree(&mut spawned.child);
        let err_text = String::from_utf8_lossy(&spawned.stderr_buf.lock().unwrap()).into_owned();
        assert!(!err_text.contains("top-secret-lsp-token"), "leaked secret: {err_text}");
    }
}
