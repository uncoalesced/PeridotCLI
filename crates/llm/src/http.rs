//! Two transports, no dependencies:
//! - `post_loopback`: std TcpStream, plain HTTP/1.1, only to 127.0.0.1 (local engines).
//! - `post_curl`: Windows `curl.exe` (Schannel TLS). The whole request (URL, headers with the key,
//!   body) is written to curl's stdin as a config file (`--config -`), so nothing secret is on
//!   the command line or on disk.

use crate::LlmError;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};
use std::time::Duration;

pub const TIMEOUT_SECS: u64 = 600;

#[derive(Debug, PartialEq)]
pub struct Url {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub path: String,
}

pub fn parse_url(s: &str) -> Result<Url, LlmError> {
    let bad = || LlmError::new(format!("bad URL '{s}'"), None);
    let (scheme, rest) = s.split_once("://").ok_or_else(bad)?;
    let (authority, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(bad());
    }
    let default_port = match scheme {
        "http" => 80,
        "https" => 443,
        _ => return Err(bad()),
    };
    let (host, port) = match authority.rsplit_once(':') {
        Some((h, p)) => (h, p.parse::<u16>().map_err(|_| bad())?),
        None => (authority, default_port),
    };
    Ok(Url { scheme: scheme.into(), host: host.to_ascii_lowercase(), port, path: path.into() })
}

/// Local engines: plain http on 127.0.0.1 only.
pub fn check_local_url(s: &str) -> Result<Url, LlmError> {
    let u = parse_url(s)?;
    if u.scheme != "http" || u.host != "127.0.0.1" {
        return Err(LlmError::new(format!("local engine URL must be http://127.0.0.1:PORT, got '{s}'"), None));
    }
    Ok(u)
}

/// Cloud: https anywhere; plain http only to 127.0.0.1 (tests, a local proxy).
pub fn check_cloud_url(s: &str) -> Result<Url, LlmError> {
    let u = parse_url(s)?;
    if u.scheme == "https" || (u.scheme == "http" && u.host == "127.0.0.1") {
        Ok(u)
    } else {
        Err(LlmError::new(format!("cloud URL must use https (plain http only for 127.0.0.1), got '{s}'"), None))
    }
}

/// POST over plain HTTP to 127.0.0.1. Returns (status, body).
pub fn post_loopback(url: &str, headers: &[(&str, &str)], body: &str) -> Result<(u16, String), LlmError> {
    let u = check_local_url(url)?;
    let err = |e: std::io::Error| LlmError::new(format!("{url}: {e}"), None);
    let mut s = TcpStream::connect((u.host.as_str(), u.port)).map_err(err)?;
    s.set_read_timeout(Some(Duration::from_secs(TIMEOUT_SECS))).map_err(err)?;
    let path = if u.path.is_empty() { "/" } else { u.path.as_str() };
    let mut req = format!(
        "POST {path} HTTP/1.1\r\nHost: {}:{}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
        u.host,
        u.port,
        body.len()
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).and_then(|_| s.write_all(body.as_bytes())).map_err(err)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(err)?;
    parse_response(&raw).ok_or_else(|| LlmError::new(format!("{url}: malformed HTTP response"), None))
}

/// GET over plain HTTP to 127.0.0.1. Returns (status, body).
pub fn get_loopback(url: &str, headers: &[(&str, &str)], timeout_secs: u64) -> Result<(u16, String), LlmError> {
    let u = check_local_url(url)?;
    let err = |e: std::io::Error| LlmError::new(format!("{url}: {e}"), None);
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], u.port));
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let mut s = TcpStream::connect_timeout(&addr, timeout).map_err(err)?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    let path = if u.path.is_empty() { "/" } else { u.path.as_str() };
    let mut req = format!(
        "GET {path} HTTP/1.1\r\nHost: {}:{}\r\nConnection: close\r\n",
        u.host, u.port
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).map_err(err)?;
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).map_err(err)?;
    parse_response(&raw).ok_or_else(|| LlmError::new(format!("{url}: malformed HTTP response"), None))
}

/// Fast health check for loopback local engines (`GET /health`).
pub fn check_health(base_url: &str) -> Result<(), LlmError> {
    let u = check_local_url(base_url)?;
    let err = |e: std::io::Error| LlmError::new(format!("{base_url}: {e}"), None);
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], u.port));
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(2)).map_err(err)?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = s.set_write_timeout(Some(Duration::from_secs(2)));
    let req = format!(
        "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\r\n",
        u.port
    );
    s.write_all(req.as_bytes()).map_err(err)?;
    let mut raw = Vec::new();
    let _ = s.read_to_end(&mut raw);
    let (status, body) = parse_response(&raw)
        .ok_or_else(|| LlmError::new(format!("{base_url}/health: malformed HTTP response"), None))?;
    if (200..300).contains(&status) {
        Ok(())
    } else {
        Err(LlmError::new(format!("{base_url}/health: HTTP {status}: {}", body.trim()), None))
    }
}

fn parse_response(raw: &[u8]) -> Option<(u16, String)> {
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..split]).ok()?;
    let status: u16 = head.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut body = raw[split + 4..].to_vec();
    let chunked = head.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    if chunked {
        body = dechunk(&body)?;
    }
    Some((status, String::from_utf8_lossy(&body).into_owned()))
}

fn dechunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n")?;
        let size_txt = std::str::from_utf8(&b[..eol]).ok()?;
        let size = usize::from_str_radix(size_txt.split(';').next()?.trim(), 16).ok()?;
        b = &b[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(b.get(..size)?);
        b = b.get(size + 2..)?;
    }
}

fn curl_exe() -> String {
    if let Ok(p) = std::env::var("PERIDOT_CURL") {
        let t = p.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    #[cfg(windows)]
    {
        let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let p = format!(r"{sys}\System32\curl.exe");
        if std::path::Path::new(&p).exists() {
            return p;
        }
        "curl.exe".into()
    }
    #[cfg(not(windows))]
    {
        "curl".into()
    }
}

/// Quote a value for a curl config file.
fn cfg_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Pre-flight secret/canary scrubber for outbound cloud request bodies.
/// Redacts any configured secret value (len >= 6) or canary token before transmission.
pub fn scrub_outbound_body(body: &str, secrets: &[&str]) -> (String, usize) {
    let mut out = body.to_string();
    let mut hits = 0usize;
    for s in secrets {
        let trimmed = s.trim();
        if trimmed.len() >= 6 && out.contains(trimmed) {
            hits += out.matches(trimmed).count();
            out = out.replace(trimmed, "[REDACTED]");
        }
    }
    (out, hits)
}

/// Optional configured outbound secret/canary values (`PERIDOT_OUTBOUND_CANARIES` `;`-separated plus active env vars).
fn collect_outbound_secrets(explicit_secret: Option<&str>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(s) = explicit_secret {
        if s.len() >= 6 {
            out.push(s.to_string());
        }
    }
    if let Ok(raw) = std::env::var("PERIDOT_OUTBOUND_CANARIES") {
        for c in raw.split(';').map(str::trim).filter(|c| c.len() >= 6) {
            out.push(c.to_string());
        }
    }
    for var in ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "GEMINI_API_KEY", "NVIDIA_API_KEY", "NIM_API_KEY", "HF_TOKEN"] {
        if let Ok(val) = std::env::var(var) {
            let t = val.trim();
            if t.len() >= 8 {
                out.push(t.to_string());
            }
        }
    }
    out
}

/// Shared curl executor for GET and POST requests via `--config -` on stdin.
fn exec_curl(
    url: &str,
    method: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
    secret: Option<&str>,
    timeout_secs: u64,
) -> Result<(u16, String), LlmError> {
    check_cloud_url(url)?;
    // Header names/values and the body go into a line-based config: no control characters allowed,
    // or a crafted value could add config lines. The JSON writer emits pure ASCII with escapes.
    let scrubbed_body = if let Some(b) = body {
        let secrets_owned = collect_outbound_secrets(secret);
        let refs: Vec<&str> = secrets_owned.iter().map(String::as_str).collect();
        let (clean_body, _hits) = scrub_outbound_body(b, &refs);
        Some(clean_body)
    } else {
        None
    };
    let body = scrubbed_body.as_deref();
    let clean = |s: &str| s.chars().all(|c| (' '..='~').contains(&c));
    if !clean(url)
        || !headers.iter().all(|(k, v)| clean(k) && clean(v))
        || body.is_some_and(|b| !clean(b))
    {
        return Err(LlmError::new("request has control or non-ASCII characters in URL, header or body", secret));
    }
    let mut cfg = String::new();
    cfg.push_str(&format!("url = {}\n", cfg_quote(url)));
    cfg.push_str(&format!("request = {}\nsilent\nshow-error\n", cfg_quote(method)));
    cfg.push_str(&format!("max-time = {timeout_secs}\n"));
    cfg.push_str("noproxy = \"127.0.0.1\"\n");
    if body.is_some() {
        cfg.push_str("header = \"Content-Type: application/json\"\n");
        // No `Expect: 100-continue` round trip for bodies over 1 MB.
        cfg.push_str("header = \"Expect:\"\n");
    }
    for (k, v) in headers {
        cfg.push_str(&format!("header = {}\n", cfg_quote(&format!("{k}: {v}"))));
    }
    if let Some(b) = body {
        cfg.push_str(&format!("data-raw = {}\n", cfg_quote(b)));
    }
    cfg.push_str("write-out = \"\\n%{http_code}\"\n");

    let exe = curl_exe();
    // -q: ignore the user's .curlrc, so only this config applies.
    let mut child = Command::new(&exe)
        .args(["-q", "--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            let hint = if cfg!(windows) {
                "curl.exe ships with Windows 10 1803+"
            } else {
                "install curl via your package manager"
            };
            LlmError::new(format!("cannot run {exe}: {e} ({hint})"), secret)
        })?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let writer = std::thread::spawn(move || {
        let r = stdin.write_all(cfg.as_bytes());
        drop(stdin);
        r
    });
    let out = child.wait_with_output().map_err(|e| LlmError::new(format!("curl: {e}"), secret))?;
    let _ = writer.join();
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(LlmError::new(format!("curl failed ({}): {}", out.status, err.trim()), secret));
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let (resp_body, code) = text.rsplit_once('\n').unwrap_or(("", text.as_str()));
    let status = code.trim().parse::<u16>().map_err(|_| LlmError::new("curl: no HTTP status in output", secret))?;
    Ok((status, resp_body.to_string()))
}

/// POST through curl. `secret` is redacted from any error text.
pub fn post_curl(url: &str, headers: &[(&str, &str)], body: &str, secret: Option<&str>) -> Result<(u16, String), LlmError> {
    exec_curl(url, "POST", headers, Some(body), secret, TIMEOUT_SECS)
}

/// GET through curl with a caller-supplied timeout. `secret` is redacted from any error text.
pub fn get_curl(url: &str, headers: &[(&str, &str)], secret: Option<&str>, timeout_secs: u64) -> Result<(u16, String), LlmError> {
    exec_curl(url, "GET", headers, None, secret, timeout_secs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_policy() {
        assert!(check_local_url("http://127.0.0.1:8080").is_ok());
        assert!(check_local_url("http://localhost:8080").is_err());
        assert!(check_local_url("http://0.0.0.0:8080").is_err());
        assert!(check_local_url("https://127.0.0.1:8080").is_err());
        assert!(check_cloud_url("https://api.anthropic.com").is_ok());
        assert!(check_cloud_url("http://example.com").is_err());
        assert!(check_cloud_url("http://127.0.0.1:9").is_ok());
        assert!(check_cloud_url("https://user:pw@example.com").is_err());
        assert!(check_cloud_url("ftp://example.com").is_err());
    }

    #[test]
    fn chunked_body_is_decoded() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3\r\n:1}\r\n0\r\n\r\n";
        assert_eq!(parse_response(raw), Some((200, "{\"a\":1}".into())));
    }

    #[test]
    fn curl_sends_a_2mb_body_from_stdin_config() {
        let big = format!("{{\"x\":\"{}\"}}", "a".repeat(2 * 1024 * 1024));
        let (url, h) = crate::mock::serve_once(200, "{}");
        let (status, body) = post_curl(&format!("{url}/v1/x"), &[("x-api-key", "k-123456")], &big, Some("k-123456")).unwrap();
        let seen = h.join().unwrap();
        assert_eq!((status, body.as_str()), (200, "{}"));
        assert_eq!(seen.body.len(), big.len());
        assert!(seen.header("expect").map(|v| v.is_empty()).unwrap_or(true));
    }

    #[test]
    fn curl_rejects_header_injection() {
        let r = post_curl("https://example.com", &[("x-api-key", "abc\nurl = \"http://evil\"")], "{}", Some("abc"));
        assert!(r.is_err());
    }

    #[test]
    fn outbound_canary_scrubber_redacts_secrets_and_canaries() {
        let body = r#"{"msg":"leak sk-ant-api03-SUPERSECRET123 and CANARY_TOKEN_XYZ999"}"#;
        let (clean, hits) = scrub_outbound_body(body, &["sk-ant-api03-SUPERSECRET123", "CANARY_TOKEN_XYZ999", "tiny"]);
        assert_eq!(hits, 2);
        assert!(!clean.contains("SUPERSECRET123"));
        assert!(!clean.contains("CANARY_TOKEN_XYZ999"));
        assert!(clean.contains("[REDACTED]"));
    }
}
