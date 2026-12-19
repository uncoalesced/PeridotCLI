// Engineered by uncoalesced
//! Complete image & video media suite:
//! - Default-ON loopback `stable-diffusion.cpp` client (`sd-server` native async + OpenAI-compat + `sd-cli` fallback)
//!   with explicit opt-out via `[media] allow_diffusion = false` or `[media] enabled = false`.
//! - Code-rendered motion/video helpers (`OpenVideoHarness` `window.film` + `cinetic` rehearsal/credits/QA).

use pjson::{obj, Value};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const MAX_RESPONSE_BYTES: u64 = 64 * 1024 * 1024;
const DEFAULT_META_TIMEOUT_S: u64 = 15;
const DEFAULT_GEN_TIMEOUT_S: u64 = 300;

/// Check whether local image/video diffusion generation is enabled.
/// Default is ON (`true`); turns OFF when `[media] enabled = false` OR `[media] allow_diffusion = false`.
pub fn diffusion_enabled(cfg: &BTreeMap<String, String>) -> bool {
    let off = |k: &str| {
        cfg.get(k)
            .map(|v| v.trim().eq_ignore_ascii_case("false") || v.trim() == "0")
            .unwrap_or(false)
    };
    !off("media.enabled") && !off("media.allow_diffusion")
}

/// Guard loopback URL strictly to `http://127.0.0.1:<port>` (never LAN or remote hosts).
pub fn parse_loopback_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .trim()
        .strip_prefix("http://")
        .ok_or_else(|| format!("media loopback URL must start with http://127.0.0.1: '{url}'"))?;
    let (host_port, path) = match rest.split_once('/') {
        Some((hp, p)) => (hp, format!("/{p}")),
        None => (rest, "/".to_string()),
    };
    let (host, port_s) = host_port
        .split_once(':')
        .ok_or_else(|| format!("media loopback URL missing port: '{url}'"))?;
    if host != "127.0.0.1" {
        return Err(format!("media loopback URL must target 127.0.0.1 only (got '{host}')"));
    }
    let port: u16 = port_s
        .parse()
        .map_err(|_| format!("invalid port in media URL '{url}'"))?;
    Ok((host.to_string(), port, path))
}

/// Pure-Rust base64 decoder (`std` only, ignores ASCII whitespace).
pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let table = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let stripped = input
        .split_once(',')
        .filter(|(prefix, _)| prefix.starts_with("data:") && prefix.contains(";base64"))
        .map(|(_, data)| data)
        .unwrap_or(input);
    let clean: Vec<u8> = stripped
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.len() % 4 != 0 {
        return Err("invalid base64 length".into());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for chunk in clean.chunks_exact(4) {
        let a = table(chunk[0]).ok_or("invalid base64 byte")?;
        let b = table(chunk[1]).ok_or("invalid base64 byte")?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] != b'=' {
            let c = table(chunk[2]).ok_or("invalid base64 byte")?;
            out.push(((b & 0x0f) << 4) | (c >> 2));
            if chunk[3] != b'=' {
                let d = table(chunk[3]).ok_or("invalid base64 byte")?;
                out.push(((c & 0x03) << 6) | d);
            }
        }
    }
    Ok(out)
}

/// Pure-Rust base64 encoder (`std` only) for reference images, masks, and clipboard attachments.
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((bytes.len() + 2) / 3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

fn dechunk_http(mut data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = data.windows(2).position(|w| w == b"\r\n")?;
        let size_s = std::str::from_utf8(&data[..eol]).ok()?;
        let size = usize::from_str_radix(size_s.split(';').next()?.trim(), 16).ok()?;
        data = &data[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(data.get(..size)?);
        data = data.get(size + 2..)?;
    }
}

fn loopback_request_with_timeout(
    base_url: &str,
    method: &str,
    route: &str,
    json_body: Option<&str>,
    timeout_s: u64,
) -> Result<(u16, String), String> {
    let (host, port, _) = parse_loopback_url(base_url)?;
    let addr = format!("{host}:{port}");
    let sock_addr: std::net::SocketAddr = addr
        .parse()
        .map_err(|e| format!("invalid loopback addr {addr}: {e}"))?;
    let timeout = Duration::from_secs(timeout_s.max(1));
    let mut stream = TcpStream::connect_timeout(&sock_addr, timeout.min(Duration::from_secs(10)))
        .map_err(|e| format!("failed connecting to sd-server at {addr}: {e}"))?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));

    let body = json_body.unwrap_or("");
    let req = if json_body.is_some() {
        format!(
            "{method} {route} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    } else {
        format!("{method} {route} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n")
    };
    stream
        .write_all(req.as_bytes())
        .map_err(|e| format!("sd-server write failed: {e}"))?;

    let mut raw = Vec::new();
    let mut limited = stream.take(MAX_RESPONSE_BYTES + 1);
    limited
        .read_to_end(&mut raw)
        .map_err(|e| format!("sd-server read failed: {e}"))?;
    if raw.len() as u64 > MAX_RESPONSE_BYTES {
        return Err(format!(
            "sd-server response exceeded {} MiB safety cap",
            MAX_RESPONSE_BYTES / (1024 * 1024)
        ));
    }

    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response from sd-server".to_string())?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let status: u16 = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| "missing HTTP status code from sd-server".to_string())?;
    let chunked = head.lines().any(|l| {
        let lower = l.to_ascii_lowercase();
        lower.starts_with("transfer-encoding:") && lower.contains("chunked")
    });
    let body_bytes = if chunked {
        dechunk_http(&raw[split + 4..])
            .ok_or_else(|| "malformed chunked HTTP body from sd-server".to_string())?
    } else {
        raw[split + 4..].to_vec()
    };
    Ok((status, String::from_utf8_lossy(&body_bytes).into_owned()))
}

fn validate_job_id(job_id: &str) -> Result<(), String> {
    let t = job_id.trim();
    if t.is_empty()
        || t.len() > 128
        || !t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        || t.contains("..")
    {
        return Err(format!("invalid sdcpp job id '{job_id}'"));
    }
    Ok(())
}

pub struct RunningSdServer {
    child: Option<Child>,
}

impl Drop for RunningSdServer {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Auto-start loopback `sd-server` if not already responding.
/// Automatically enables `--offload-to-cpu` only when `vram_gb < 16` (omits it on larger GPUs / unified memory).
pub fn ensure_sd_server(
    base_url: &str,
    model_dir: &Path,
    sd_server_bin: Option<&Path>,
    vram_gb: u64,
    log_path: &Path,
) -> Result<RunningSdServer, String> {
    if loopback_request_with_timeout(base_url, "GET", "/sdcpp/v1/models/status", None, 2).is_ok() {
        return Ok(RunningSdServer { child: None });
    }
    let (_, port, _) = parse_loopback_url(base_url)?;
    let bin = sd_server_bin
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "sd-server.exe" } else { "sd-server" }));
    if let Some(parent) = log_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let out_log = File::create(log_path).map_err(|e| format!("sd-server log: {e}"))?;
    let err_log = out_log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&bin);
    cmd.args(["--listen-ip", "127.0.0.1", "--listen-port", &port.to_string()])
        .arg("--model-dir")
        .arg(model_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_log))
        .stderr(Stdio::from(err_log));
    if vram_gb > 0 && vram_gb < 16 {
        cmd.arg("--offload-to-cpu");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to launch {}: {e}", crate::show(&bin)))?;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if loopback_request_with_timeout(base_url, "GET", "/sdcpp/v1/models/status", None, 2).is_ok() {
            return Ok(RunningSdServer { child: Some(child) });
        }
        if let Some(st) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!("sd-server exited early ({st}); check {}", crate::show(log_path)));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("timed out starting sd-server on {base_url}"));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

pub struct SdCppClient {
    pub base_url: String,
    pub allowed: bool,
    pub meta_timeout_s: u64,
    pub gen_timeout_s: u64,
}

impl SdCppClient {
    pub fn from_config(cfg: &BTreeMap<String, String>) -> Self {
        let base_url = cfg
            .get("media.sdcpp_url")
            .cloned()
            .unwrap_or_else(|| "http://127.0.0.1:1234".to_string());
        let gen_timeout_s = cfg
            .get("media.timeout_s")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(DEFAULT_GEN_TIMEOUT_S)
            .clamp(5, 3600);
        Self {
            base_url,
            allowed: diffusion_enabled(cfg),
            meta_timeout_s: DEFAULT_META_TIMEOUT_S,
            gen_timeout_s,
        }
    }

    fn require_enabled(&self) -> Result<(), String> {
        if !self.allowed {
            return Err("diffusion generation is turned off in config ([media] allow_diffusion = false or enabled = false)".into());
        }
        Ok(())
    }

    fn get_json(&self, route: &str) -> Result<Value, String> {
        self.require_enabled()?;
        let (status, body) = loopback_request_with_timeout(&self.base_url, "GET", route, None, self.meta_timeout_s)?;
        if !(200..300).contains(&status) {
            return Err(format!("sd-server GET {route} HTTP {status}: {body}"));
        }
        pjson::parse(&body).map_err(|e| format!("invalid JSON from {route}: {e}"))
    }

    fn post_json(&self, route: &str, payload: &Value, timeout_s: u64) -> Result<Value, String> {
        self.require_enabled()?;
        let body_str = pjson::dumps(payload);
        let (status, body) = loopback_request_with_timeout(&self.base_url, "POST", route, Some(&body_str), timeout_s)?;
        if !(200..300).contains(&status) {
            return Err(format!("sd-server POST {route} HTTP {status}: {body}"));
        }
        pjson::parse(&body).map_err(|e| format!("invalid JSON from {route}: {e}"))
    }

    pub fn capabilities(&self) -> Result<Value, String> {
        self.get_json("/sdcpp/v1/capabilities")
    }

    pub fn list_recipes(&self) -> Result<Value, String> {
        self.get_json("/sdcpp/v1/recipes")
    }

    pub fn list_model_files(&self) -> Result<Value, String> {
        self.get_json("/sdcpp/v1/model-files")
    }

    pub fn models_status(&self) -> Result<Value, String> {
        self.get_json("/sdcpp/v1/models/status")
    }

    pub fn refresh_models(&self) -> Result<Value, String> {
        self.post_json("/sdcpp/v1/models/refresh", &obj([]), self.meta_timeout_s)
    }

    /// OpenAI-compatible synchronous image generation (`POST /v1/images/generations`).
    pub fn generate_image(&self, prompt: &str, size: &str, out_path: &Path) -> Result<Value, String> {
        self.require_enabled()?;
        let payload = obj([
            ("prompt", prompt.into()),
            ("size", size.into()),
            ("response_format", "b64_json".into()),
        ]);
        let val = self.post_json("/v1/images/generations", &payload, self.gen_timeout_s)?;
        save_b64_image_response(&val, out_path)
    }

    /// OpenAI-compatible image editing (`POST /v1/images/edits`).
    pub fn edit_image(&self, payload: &Value, out_path: Option<&Path>) -> Result<Value, String> {
        let val = self.post_json("/v1/images/edits", payload, self.gen_timeout_s)?;
        if let Some(out) = out_path {
            if val.get("data").is_some() {
                return save_b64_image_response(&val, out);
            }
        }
        Ok(val)
    }

    /// Native async `stable-diffusion.cpp` image generation (`POST /sdcpp/v1/img_gen`).
    /// Supports txt2img, img2img, masks, `ref_images`, `control_image`, structured `lora`, `model` recipe,
    /// `prompt_images` (`<image:ID>`), `sample_params`, `hires`, and `vae_tiling_params`.
    pub fn img_gen(&self, payload: &Value) -> Result<Value, String> {
        self.post_json("/sdcpp/v1/img_gen", payload, self.gen_timeout_s)
    }

    /// Native async `stable-diffusion.cpp` video generation (`POST /sdcpp/v1/vid_gen`).
    /// Supports Wan2.1/2.2/FastWan2.2, MiniMax-H3, LTX-2.3/2.5, HunyuanVideo 1.5, LingBot-Video,
    /// `init_image`/`end_image`, `ref_images`, `video_frames`, `fps`, `vace_strength`, `high_noise_sample_params`.
    pub fn submit_video_job(&self, payload: &Value) -> Result<Value, String> {
        self.post_json("/sdcpp/v1/vid_gen", payload, self.gen_timeout_s)
    }

    pub fn get_job(&self, job_id: &str) -> Result<Value, String> {
        validate_job_id(job_id)?;
        self.get_json(&format!("/sdcpp/v1/jobs/{job_id}"))
    }

    pub fn cancel_job(&self, job_id: &str) -> Result<Value, String> {
        validate_job_id(job_id)?;
        self.post_json(&format!("/sdcpp/v1/jobs/{job_id}/cancel"), &obj([]), self.meta_timeout_s)
    }

    /// Poll `/sdcpp/v1/jobs/{id}` until terminal status (`completed`/`done`/`failed`/`cancelled`).
    pub fn poll_job_until_done(&self, job_id: &str, timeout_s: u64) -> Result<Value, String> {
        validate_job_id(job_id)?;
        let deadline = Instant::now() + Duration::from_secs(timeout_s.max(1));
        loop {
            let st = self.get_job(job_id)?;
            let status = st
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_ascii_lowercase();
            if matches!(status.as_str(), "done" | "completed" | "succeeded") {
                return Ok(st);
            }
            if matches!(status.as_str(), "failed" | "error" | "cancelled" | "canceled") {
                return Err(format!("sd-server job '{job_id}' ended with status '{status}': {}", pjson::dumps(&st)));
            }
            if Instant::now() >= deadline {
                return Err(format!("timed out waiting for sd-server job '{job_id}' after {timeout_s}s"));
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

fn save_b64_image_response(val: &Value, out_path: &Path) -> Result<Value, String> {
    let b64 = val
        .get("data")
        .and_then(|d| d.as_arr())
        .and_then(|items| items.first())
        .and_then(|it| it.get("b64_json"))
        .and_then(Value::as_str)
        .ok_or_else(|| "sd-server response missing data[0].b64_json".to_string())?;
    let bytes = base64_decode(b64)?;
    crate::write_atomic(out_path, &bytes)?;
    Ok(obj([
        ("path", crate::show(out_path).into()),
        ("bytes", (bytes.len() as i64).into()),
    ]))
}

/// Optional `sd-cli` local subprocess fallback when `sd-server` is not running.
pub fn run_sd_cli(
    sd_cli_bin: Option<&Path>,
    model_path: &Path,
    prompt: &str,
    negative_prompt: Option<&str>,
    width: u32,
    height: u32,
    steps: u32,
    cfg_scale: f64,
    out_path: &Path,
) -> Result<Value, String> {
    let bin = sd_cli_bin
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "sd-cli.exe" } else { "sd-cli" }));
    let mut cmd = Command::new(&bin);
    cmd.arg("-m")
        .arg(model_path)
        .args(["-p", prompt])
        .args(["-W", &width.to_string(), "-H", &height.to_string()])
        .args(["--steps", &steps.to_string(), "--cfg-scale", &format!("{cfg_scale:.2}")])
        .arg("-o")
        .arg(out_path)
        .stdin(Stdio::null());
    if let Some(neg) = negative_prompt.filter(|s| !s.trim().is_empty()) {
        cmd.args(["-n", neg]);
    }
    let out = cmd
        .output()
        .map_err(|e| format!("failed to run {}: {e}", crate::show(&bin)))?;
    if !out.status.success() {
        return Err(format!("sd-cli failed ({}): {}", out.status, String::from_utf8_lossy(&out.stderr).trim()));
    }
    let len = fs::metadata(out_path).map(|m| m.len()).unwrap_or(0);
    Ok(obj([
        ("path", crate::show(out_path).into()),
        ("bytes", (len as i64).into()),
        ("engine", "sd-cli".into()),
    ]))
}

/// Build an OpenAI-compatible cloud image payload (`POST /v1/images/generations`) without sending it.
pub fn build_cloud_image_request(provider: &str, model: &str, prompt: &str, size: &str) -> Result<(String, Value), String> {
    match provider.trim().to_ascii_lowercase().as_str() {
        "openai" => Ok((
            "https://api.openai.com/v1/images/generations".into(),
            obj([
                ("model", model.into()),
                ("prompt", prompt.into()),
                ("size", size.into()),
                ("response_format", "b64_json".into()),
            ]),
        )),
        "gemini" => Ok((
            format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:predict"),
            obj([
                ("instances", Value::Arr(vec![obj([("prompt", prompt.into())])])),
                ("parameters", obj([("sampleCount", Value::Int(1))])),
            ]),
        )),
        other => Err(format!("unsupported cloud image provider '{other}' (use: openai, gemini)")),
    }
}

/// Scaffold an OpenVideoHarness-compatible project folder (`.ovh/project.json`, `assets/ledger.json`, `BRIEF.md`, `index.html`).
pub fn ovh_init_project(dir: &Path, title: &str, max_budget_usd: f64) -> Result<PathBuf, String> {
    fs::create_dir_all(dir.join(".ovh")).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir.join("assets")).map_err(|e| e.to_string())?;
    let project_json = obj([
        ("title", title.into()),
        ("format", Value::Int(1)),
        ("engine", "window.film".into()),
    ]);
    crate::write_atomic(&dir.join(".ovh").join("project.json"), pjson::dumps(&project_json).as_bytes())?;
    let ledger = obj([
        ("max_budget_usd", Value::Float(max_budget_usd.max(0.0))),
        ("spent_usd", Value::Float(0.0)),
        ("entries", Value::Arr(Vec::new())),
    ]);
    crate::write_atomic(&dir.join("assets").join("ledger.json"), pjson::dumps(&ledger).as_bytes())?;
    if !dir.join("BRIEF.md").exists() {
        crate::write_atomic(
            &dir.join("BRIEF.md"),
            format!("# {title}\n\n- Engine: deterministic `window.film` (`frame(t)`)\n").as_bytes(),
        )?;
    }
    if !dir.join("index.html").exists() {
        let html = format!(
            "<!doctype html>\n<html><head><meta charset=\"utf-8\"><title>{title}</title></head>\n\
             <body style=\"margin:0;background:#111;color:#eff9f0;font-family:monospace\">\n\
             <canvas id=\"c\" width=\"1280\" height=\"720\"></canvas>\n\
             <script>\n\
             const ctx = document.getElementById('c').getContext('2d');\n\
             window.film = {{\n\
               fps: 30,\n\
               duration: 5,\n\
               frame(t) {{\n\
                 ctx.fillStyle = '#0a0a0a'; ctx.fillRect(0, 0, 1280, 720);\n\
                 ctx.fillStyle = '#00ff19'; ctx.font = 'bold 48px monospace';\n\
                 ctx.fillText('{title}', 80, 340);\n\
                 ctx.fillStyle = '#eff9f0'; ctx.font = '24px monospace';\n\
                 ctx.fillText('t = ' + t.toFixed(2) + 's', 80, 400);\n\
               }}\n\
             }};\n\
             window.film.frame(0);\n\
             </script></body></html>\n"
        );
        crate::write_atomic(&dir.join("index.html"), html.as_bytes())?;
    }
    Ok(dir.to_path_buf())
}

/// Enforce OpenVideoHarness budget ledger guard before any paid external asset step.
pub fn ovh_check_budget(project_dir: &Path, requested_usd: f64) -> Result<(), String> {
    let raw = fs::read_to_string(project_dir.join("assets").join("ledger.json"))
        .map_err(|e| format!("missing assets/ledger.json: {e}"))?;
    let val = pjson::parse(&raw)?;
    let max_b = val.get("max_budget_usd").and_then(Value::as_f64).unwrap_or(0.0);
    let spent = val.get("spent_usd").and_then(Value::as_f64).unwrap_or(0.0);
    if requested_usd < 0.0 || spent + requested_usd > max_b {
        return Err(format!(
            "OVH budget exceeded: spent ${spent:.2} + requested ${requested_usd:.2} > max ${max_b:.2}"
        ));
    }
    Ok(())
}

/// Check a rendered video via OpenVideoHarness `bin/vh check` when configured, else built-in `ffprobe` QA.
pub fn ovh_check_video(video_path: &Path, ovh_dir: Option<&Path>) -> Result<Value, String> {
    if let Some(dir) = ovh_dir {
        let vh = if cfg!(windows) { dir.join("bin").join("vh.cmd") } else { dir.join("bin").join("vh") };
        if vh.is_file() {
            let out = Command::new(&vh)
                .arg("check")
                .arg(video_path)
                .output()
                .map_err(|e| format!("vh check failed: {e}"))?;
            let text = format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            );
            return Ok(obj([
                ("tool", "ovh-vh".into()),
                ("ok", out.status.success().into()),
                ("output", text.trim().into()),
            ]));
        }
    }
    let probe = ffprobe_qa(video_path)?;
    Ok(obj([
        ("tool", "ffprobe".into()),
        ("ok", true.into()),
        ("probe", probe),
    ]))
}

/// Serve a single static file request safely from `root` (loopback `window.film` helper, no traversal).
pub fn resolve_static_asset(root: &Path, url_path: &str) -> Result<PathBuf, String> {
    let clean = url_path.split('?').next().unwrap_or("/").trim_start_matches('/');
    let rel = if clean.is_empty() { Path::new("index.html") } else { Path::new(clean) };
    if rel.is_absolute() {
        return Err("absolute path rejected".into());
    }
    for comp in rel.components() {
        match comp {
            Component::CurDir | Component::Normal(_) => {}
            _ => return Err("path traversal rejected".into()),
        }
    }
    let joined = root.join(rel);
    let base_canon = fs::canonicalize(root).map_err(|e| e.to_string())?;
    let target_canon = fs::canonicalize(&joined).map_err(|e| e.to_string())?;
    if !target_canon.starts_with(&base_canon) {
        return Err("static asset escapes project root".into());
    }
    Ok(target_canon)
}

fn content_type_for(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        _ => "application/octet-stream",
    }
}

/// Bind an ephemeral `127.0.0.1` listener for `window.film` static previews (returns listener + URL).
pub fn bind_window_film_host() -> Result<(TcpListener, String), String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    Ok((listener, format!("http://127.0.0.1:{port}/")))
}

/// Serve `max_requests` loopback HTTP GET requests from `root` (strict path containment).
pub fn serve_window_film_loop(listener: &TcpListener, root: &Path, max_requests: Option<usize>) -> Result<(), String> {
    let mut served = 0usize;
    for stream in listener.incoming() {
        let mut sock = stream.map_err(|e| e.to_string())?;
        let mut buf = [0u8; 4096];
        let n = sock.read(&mut buf).unwrap_or(0);
        if n > 0 {
            let req = String::from_utf8_lossy(&buf[..n]);
            let req_path = req
                .lines()
                .next()
                .and_then(|l| l.split_whitespace().nth(1))
                .unwrap_or("/");
            match resolve_static_asset(root, req_path).and_then(|p| {
                fs::read(&p).map(|b| (p, b)).map_err(|e| e.to_string())
            }) {
                Ok((p, bytes)) => {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {}\r\nContent-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
                        content_type_for(&p),
                        bytes.len()
                    );
                    let _ = sock.write_all(hdr.as_bytes());
                    let _ = sock.write_all(&bytes);
                }
                Err(_) => {
                    let _ = sock.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\nConnection: close\r\n\r\nnot found");
                }
            }
        }
        served += 1;
        if let Some(max) = max_requests {
            if served >= max {
                break;
            }
        }
    }
    Ok(())
}

/// Pure-JSON `cinetic` script rehearsal validator (`edit.json` timings, overlap, reading speed WPM).
pub fn rehearse_edit_json(raw_json: &str) -> Result<Value, String> {
    let val = pjson::parse(raw_json).map_err(|e| format!("invalid edit.json: {e}"))?;
    let fps = val.get("fps").and_then(Value::as_f64).unwrap_or(30.0).max(1.0);
    let events = val
        .get("events")
        .and_then(|v| match v {
            Value::Arr(a) => Some(a),
            _ => None,
        })
        .ok_or_else(|| "edit.json missing 'events' array".to_string())?;

    let mut warnings = Vec::new();
    let mut max_frame = 0.0f64;
    for (idx, ev) in events.iter().enumerate() {
        let start_f = ev.get("frame").and_then(Value::as_f64).unwrap_or(0.0);
        let read_until = ev.get("read_until").and_then(Value::as_f64).unwrap_or(start_f + fps);
        let text = ev.get("line").and_then(Value::as_str).unwrap_or("");
        if read_until < start_f {
            warnings.push(format!("event[{idx}]: read_until ({read_until}) precedes frame ({start_f})"));
        }
        let dur_s = ((read_until - start_f) / fps).max(0.01);
        let words = text.split_whitespace().count();
        let wpm = (words as f64) / (dur_s / 60.0);
        if words > 0 && wpm > 220.0 {
            warnings.push(format!("event[{idx}]: reading speed {wpm:.0} WPM exceeds 220 WPM"));
        }
        if read_until > max_frame {
            max_frame = read_until;
        }
    }
    Ok(obj([
        ("fps", Value::Float(fps)),
        ("event_count", (events.len() as i64).into()),
        ("duration_s", Value::Float(max_frame / fps)),
        ("warnings", Value::Arr(warnings.into_iter().map(Value::Str).collect())),
    ]))
}

/// Offline `cinetic` audio catalog search & `CREDITS.md` emitter.
pub fn search_catalog_and_emit_credits(catalog_json: &str, query: &str) -> Result<(Vec<Value>, String), String> {
    let val = pjson::parse(catalog_json).map_err(|e| format!("invalid catalog.json: {e}"))?;
    let items = match val {
        Value::Arr(a) => a,
        Value::Obj(m) => m
            .get("tracks")
            .and_then(|v| match v {
                Value::Arr(a) => Some(a.clone()),
                _ => None,
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    let q = query.trim().to_ascii_lowercase();
    let mut hits = Vec::new();
    let mut credits = vec!["# Audio Credits\n".to_string()];
    for item in items {
        let title = item.get("title").and_then(Value::as_str).unwrap_or("untitled");
        let license = item.get("license").and_then(Value::as_str).unwrap_or("unspecified");
        let tags = item.get("tags").and_then(Value::as_str).unwrap_or("");
        if !q.is_empty()
            && !title.to_ascii_lowercase().contains(&q)
            && !tags.to_ascii_lowercase().contains(&q)
        {
            continue;
        }
        let hash = crate::sha256::sha256_hex(title.as_bytes());
        credits.push(format!("- **{title}** — License: {license} (id-sha256: `{}`)", &hash[..12]));
        hits.push(item);
    }
    Ok((hits, credits.join("\n")))
}

/// Run `ffprobe` on a video file if installed on `PATH`.
pub fn ffprobe_qa(video_path: &Path) -> Result<Value, String> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
        ])
        .arg(video_path)
        .output()
        .map_err(|e| format!("ffprobe not available: {e}"))?;
    if !out.status.success() {
        return Err(format!("ffprobe failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    pjson::parse(&String::from_utf8_lossy(&out.stdout))
        .map_err(|e| format!("invalid ffprobe JSON: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn diffusion_defaults_on_and_respects_opt_out() {
        let empty = BTreeMap::new();
        assert!(diffusion_enabled(&empty), "diffusion should default ON");

        let mut opt_out = BTreeMap::new();
        opt_out.insert("media.allow_diffusion".into(), "false".into());
        assert!(!diffusion_enabled(&opt_out));
        let client = SdCppClient::from_config(&opt_out);
        let tmp = crate::test_scratch_dir("media_off");
        let err = client.generate_image("cat", "512x512", &tmp.join("x.png")).unwrap_err();
        assert!(err.contains("turned off"));

        let mut off_all = BTreeMap::new();
        off_all.insert("media.enabled".into(), "false".into());
        assert!(!diffusion_enabled(&off_all));
    }

    #[test]
    fn base64_roundtrip_and_data_uri_decode() {
        let raw = b"peridot-media-12345";
        let enc = base64_encode(raw);
        assert_eq!(base64_decode(&enc).unwrap(), raw);
        let uri = format!("data:image/png;base64,{enc}");
        assert_eq!(base64_decode(&uri).unwrap(), raw);
    }

    #[test]
    fn sdcpp_full_mock_endpoints_and_chunked_decoding() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            for _ in 0..8 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = sock.read(&mut buf).unwrap();
                let req = String::from_utf8_lossy(&buf[..n]);
                let first = req.lines().next().unwrap_or("");
                let resp = if first.starts_with("POST /v1/images/generations") {
                    let b = r#"{"data":[{"b64_json":"aGVsbG8="}]}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                } else if first.starts_with("POST /sdcpp/v1/img_gen") {
                    let b = r#"{"id":"job-img","kind":"img_gen","status":"queued"}"#;
                    format!("HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                } else if first.starts_with("POST /v1/images/edits") {
                    let b = r#"{"data":[{"b64_json":"ZWRpdA=="}]}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                } else if first.starts_with("POST /sdcpp/v1/vid_gen") {
                    let b = r#"{"id":"job-1","job_id":"job-1","status":"queued"}"#;
                    format!("HTTP/1.1 202 Accepted\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                } else if first.starts_with("POST /sdcpp/v1/jobs/job-1/cancel") {
                    let b = r#"{"id":"job-1","cancel_requested":true}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                } else if first.starts_with("GET /sdcpp/v1/recipes") {
                    let c = r#"{"recipes":[{"id":"flux1-dev"}]}"#;
                    format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n{:x}\r\n{c}\r\n0\r\n\r\n", c.len())
                } else if first.starts_with("GET /sdcpp/v1/capabilities") {
                    let b = r#"{"generation_model_selection":true}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                } else {
                    let b = r#"{"job_id":"job-1","status":"completed"}"#;
                    format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}", b.len())
                };
                let _ = sock.write_all(resp.as_bytes());
            }
        });

        let mut cfg = BTreeMap::new();
        cfg.insert("media.sdcpp_url".into(), format!("http://127.0.0.1:{port}"));
        cfg.insert("media.timeout_s".into(), "60".into());
        let client = SdCppClient::from_config(&cfg);
        assert_eq!(client.gen_timeout_s, 60);

        let tmp = crate::test_scratch_dir("media_mock_full");
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let img_res = client.generate_image("test", "256x256", &tmp.join("out.bin")).unwrap();
        assert_eq!(img_res.get("bytes").and_then(Value::as_int), Some(5));
        assert_eq!(fs::read(tmp.join("out.bin")).unwrap(), b"hello");

        let img_job = client.img_gen(&obj([("prompt", "hi".into())])).unwrap();
        assert_eq!(img_job.get("id").and_then(Value::as_str), Some("job-img"));

        let edit_res = client.edit_image(&obj([("prompt", "relight".into())]), Some(&tmp.join("edit.bin"))).unwrap();
        assert_eq!(edit_res.get("bytes").and_then(Value::as_int), Some(4));

        let job = client.submit_video_job(&obj([("prompt", "pan".into()), ("video_frames", Value::Int(17))])).unwrap();
        assert_eq!(job.get("id").and_then(Value::as_str), Some("job-1"));

        let canc = client.cancel_job("job-1").unwrap();
        assert_eq!(canc.get("cancel_requested").map(Value::truthy), Some(true));

        let recs = client.list_recipes().unwrap();
        assert_eq!(recs.get("recipes").and_then(Value::as_arr).map(|a| a.len()), Some(1));

        let caps = client.capabilities().unwrap();
        assert_eq!(caps.get("generation_model_selection").map(Value::truthy), Some(true));

        let done = client.poll_job_until_done("job-1", 5).unwrap();
        assert_eq!(done.get("status").and_then(Value::as_str), Some("completed"));

        handle.join().unwrap();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ovh_ledger_budget_and_window_film_static_host() {
        let tmp = crate::test_scratch_dir("ovh_test");
        let _ = fs::remove_dir_all(&tmp);
        ovh_init_project(&tmp, "Demo Film", 5.0).unwrap();
        assert!(tmp.join("index.html").is_file());
        let html = fs::read_to_string(tmp.join("index.html")).unwrap();
        assert!(html.contains("window.film"));
        ovh_check_budget(&tmp, 2.5).unwrap();
        assert!(ovh_check_budget(&tmp, 10.0).unwrap_err().contains("budget exceeded"));

        let ok = resolve_static_asset(&tmp, "/index.html").unwrap();
        assert!(ok.ends_with("index.html"));
        assert!(resolve_static_asset(&tmp, "/../secret.txt").is_err());

        let (listener, url) = bind_window_film_host().unwrap();
        assert!(url.starts_with("http://127.0.0.1:"));
        let root_srv = tmp.clone();
        let srv = thread::spawn(move || serve_window_film_loop(&listener, &root_srv, Some(1)));
        let (_, port, _) = parse_loopback_url(&url).unwrap();
        let mut client = TcpStream::connect(format!("127.0.0.1:{port}")).unwrap();
        client.write_all(b"GET /index.html HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").unwrap();
        let mut resp = String::new();
        client.read_to_string(&mut resp).unwrap();
        assert!(resp.contains("200 OK") && resp.contains("window.film"));
        srv.join().unwrap().unwrap();
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn cinetic_edit_json_rehearsal_and_catalog_credits() {
        let edit = r#"{"fps":30,"events":[{"frame":0,"read_until":30,"line":"One two three four five six seven eight"}]}"#;
        let rep = rehearse_edit_json(edit).unwrap();
        assert_eq!(rep.get("event_count").and_then(Value::as_int), Some(1));
        let warn_cnt = match rep.get("warnings") {
            Some(Value::Arr(a)) => a.len(),
            _ => 0,
        };
        assert_eq!(warn_cnt, 1, "should warn when reading speed > 220 WPM");

        let cat = r#"{"tracks":[{"title":"Pulse Bed","tags":"ambient synth","license":"CC0"},{"title":"Kick Hit","tags":"sfx","license":"CC-BY"}]}"#;
        let (hits, credits) = search_catalog_and_emit_credits(cat, "ambient").unwrap();
        assert_eq!(hits.len(), 1);
        assert!(credits.contains("Pulse Bed"));
        assert!(credits.contains("CC0"));
        assert!(!credits.contains("Kick Hit"));
    }
}
