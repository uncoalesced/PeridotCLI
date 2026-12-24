// Engineered by uncoalesced
//! Local engine (`llama-server`) health check, VRAM auto-start, and `local_model` delegation.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct RunningEngine {
    child: Option<Child>,
}

impl Drop for RunningEngine {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Named local engine pool entry parsed from `[engine.instances.<name>]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalInstanceSpec {
    pub name: String,
    pub base_url: String,
    pub model: Option<String>,
    pub parallel_slots: usize,
    pub device: Option<String>,
}

/// Resolve parallel slots for `llama-server`: explicit `[engine] parallel_slots` > cached hardware recommendation > 1.
pub fn resolve_parallel_slots(cfg: &BTreeMap<String, String>) -> usize {
    if let Some(raw) = cfg.get("engine.parallel_slots").map(String::as_str) {
        let t = raw.trim();
        if !t.is_empty() && !t.eq_ignore_ascii_case("auto") {
            if let Ok(n) = t.parse::<usize>() {
                return n.max(1);
            }
        }
    }
    crate::hardware::load_cached_hardware()
        .map(|h| h.recommended_local_slots)
        .unwrap_or(1)
        .max(1)
}

/// Parse `[engine.instances.<id>]` entries for multi-instance local pools (e.g., parallel Qwen 4 instances).
pub fn parse_local_instances(cfg: &BTreeMap<String, String>) -> Vec<LocalInstanceSpec> {
    let mut grouped: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for (k, v) in cfg {
        let Some(rest) = k.strip_prefix("engine.instances.") else { continue };
        let Some((name, field)) = rest.split_once('.') else { continue };
        grouped
            .entry(name.to_string())
            .or_default()
            .insert(field.to_string(), v.to_string());
    }
    let mut out = Vec::new();
    for (name, fields) in grouped {
        let base_url = fields
            .get("base_url")
            .cloned()
            .or_else(|| fields.get("port").map(|p| format!("http://127.0.0.1:{}", p.trim())))
            .unwrap_or_else(|| llm::defaults::LOCAL_URL.to_string());
        let parallel_slots = fields
            .get("parallel_slots")
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1)
            .max(1);
        out.push(LocalInstanceSpec {
            name,
            base_url,
            model: fields.get("model").cloned(),
            parallel_slots,
            device: fields.get("device").cloned(),
        });
    }
    out
}

pub fn is_local_kind(kind: &str) -> bool {
    matches!(kind, "llama-server" | "strata-poly")
}

/// Resolve the active local engine kind from `[engine] kind`, `[defaults] provider`,
/// or a named `[providers.<name>]` entry, falling back to `"llama-server"`.
pub fn resolve_local_engine_kind(cfg: &BTreeMap<String, String>) -> String {
    if let Some(k) = cfg.get("engine.kind").map(|s| s.trim()).filter(|s| is_local_kind(s)) {
        return k.to_string();
    }
    if let Some(def) = cfg.get("defaults.provider").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        if is_local_kind(def) {
            return def.to_string();
        }
        if let Some(pk) = cfg
            .get(&format!("providers.{def}.kind"))
            .map(|s| s.trim())
            .filter(|s| is_local_kind(s))
        {
            return pk.to_string();
        }
    }
    "llama-server".to_string()
}

pub fn resolve_llama_bin(cfg: &BTreeMap<String, String>) -> Option<PathBuf> {
    if let Some(bin) = cfg.get("engine.bin").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(bin);
        if p.is_file() {
            return Some(p);
        }
    }
    let exe_name = if cfg!(windows) { "llama-server.exe" } else { "llama-server" };
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    let home_bin = crate::home::prdt_home().join("bin").join(exe_name);
    if home_bin.is_file() {
        return Some(home_bin);
    }
    #[cfg(not(windows))]
    {
        if let Ok(prefix) = std::env::var("PREFIX") {
            let p = PathBuf::from(prefix).join("bin").join(exe_name);
            if p.is_file() {
                return Some(p);
            }
        }
        for dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
            let p = Path::new(dir).join(exe_name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

fn collect_gguf(dir: &Path, depth: usize, out: &mut Vec<(u64, PathBuf)>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            if depth > 0 {
                collect_gguf(&p, depth - 1, out);
            }
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else { continue };
        let lower = name.to_ascii_lowercase();
        if !lower.ends_with(".gguf") {
            continue;
        }
        // Skip secondary split shards (keep -00001-of- or unsplit files).
        if lower.contains("-of-") && !lower.contains("-00001-of-") {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(u64::MAX);
        out.push((size, p));
    }
}

pub fn resolve_model_path(cfg: &BTreeMap<String, String>, workspace_root: &Path) -> Option<PathBuf> {
    if let Some(m) = cfg.get("engine.model").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        let p = PathBuf::from(m);
        if p.is_file() {
            return Some(p);
        }
    }
    let search_roots = vec![
        workspace_root.join("models"),
        crate::home::prdt_home().join("models"),
    ];
    for root in search_roots {
        if !root.is_dir() {
            continue;
        }
        let mut found = Vec::new();
        collect_gguf(&root, 2, &mut found);
        found.sort_by_key(|(sz, _)| *sz);
        if let Some((_, best)) = found.into_iter().next() {
            return Some(best);
        }
    }
    None
}

fn server_log_path(cfg: &BTreeMap<String, String>) -> PathBuf {
    let base = cfg
        .get("defaults.scratch_dir")
        .or_else(|| cfg.get("engine.log_dir"))
        .map(PathBuf::from)
        .or_else(|| std::env::var("PERIDOT_CLI_SCRATCH").ok().map(PathBuf::from))
        .unwrap_or_else(crate::home::tmp_dir);
    let _ = fs::create_dir_all(&base);
    base.join("pcli-llama-server.log")
}

pub fn ensure_local_engine(
    base_url: &str,
    cfg: &BTreeMap<String, String>,
    workspace_root: &Path,
    status_cb: &mut dyn FnMut(&str),
) -> Result<RunningEngine, String> {
    if llm::http::check_health(base_url).is_ok() {
        return Ok(RunningEngine { child: None });
    }
    let u = llm::http::check_local_url(base_url).map_err(|e| e.to_string())?;
    let bin = resolve_llama_bin(cfg).ok_or_else(|| {
        format!(
            "local engine not running at {base_url} and llama-server was not found.\n\
             Configure [engine] bin = \"...\" and model = \"...\" in config.toml, or switch to a cloud provider (--provider nim|anthropic|openai|gemini)."
        )
    })?;
    let model = resolve_model_path(cfg, workspace_root).ok_or_else(|| {
        format!(
            "local engine not running at {base_url} and no .gguf model was found.\n\
             Place a .gguf in models/ or ~/.prdt/models/, or set [engine] model = \"...\" in config.toml."
        )
    })?;

    let model_name = model
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("model.gguf")
        .to_string();
    let ctx_size = cfg
        .get("engine.ctx_size")
        .map(String::as_str)
        .unwrap_or("8192");
    let ngl = cfg
        .get("engine.ngl")
        .map(String::as_str)
        .unwrap_or("99");
    let slots = resolve_parallel_slots(cfg);

    status_cb(&format!(
        "Loading {model_name} into VRAM and starting llama-server on {base_url} (slots={slots})..."
    ));

    let log_path = server_log_path(cfg);
    let out_log = File::create(&log_path)
        .map_err(|e| format!("cannot create server log {}: {e}", tools::show(&log_path)))?;
    let err_log = out_log
        .try_clone()
        .map_err(|e| format!("cannot clone server log handle: {e}"))?;

    let mut cmd = Command::new(&bin);
    cmd.arg("-m")
        .arg(&model)
        .args(["--host", "127.0.0.1", "--port", &u.port.to_string()])
        .args(["-ngl", ngl, "--ctx-size", ctx_size, "-np", &slots.to_string(), "--jinja"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_log))
        .stderr(Stdio::from(err_log));
    if let Some(dev) = cfg.get("engine.device").map(|s| s.trim()).filter(|s| !s.is_empty()) {
        cmd.args(["--device", dev]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to start {}: {e}", tools::show(&bin)))?;

    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if llm::http::check_health(base_url).is_ok() {
            status_cb(&format!("Ready: {model_name} loaded in VRAM on {base_url}"));
            return Ok(RunningEngine { child: Some(child) });
        }
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            return Err(format!(
                "llama-server exited early ({status}) while loading {model_name}; check log: {}",
                tools::show(&log_path)
            ));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "timed out waiting for llama-server on {base_url} (90s); check log: {}",
                tools::show(&log_path)
            ));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

/// Lazy `local_model` delegation handler for cloud orchestrators (e.g., NVIDIA NIM -> local VRAM model).
/// Accepts a shared engine holder so interactive sessions keep the local model warm across turns.
pub fn build_local_model_handler(
    cfg: BTreeMap<String, String>,
    workspace_root: PathBuf,
    engine_holder: std::rc::Rc<RefCell<Option<RunningEngine>>>,
) -> Box<dyn Fn(&str, Option<&str>) -> Result<String, String>> {
    let local_url = cfg
        .get("engine.base_url")
        .cloned()
        .unwrap_or_else(|| llm::defaults::LOCAL_URL.to_string());
    let local_model = cfg
        .get("engine.model")
        .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()).map(str::to_string))
        .unwrap_or_else(|| "local".to_string());

    let local_kind = resolve_local_engine_kind(&cfg);
    Box::new(move |prompt: &str, system: Option<&str>| {
        if engine_holder.borrow().is_none() {
            let eng = ensure_local_engine(&local_url, &cfg, &workspace_root, &mut |msg| {
                eprintln!("[local_model] {msg}");
            })?;
            *engine_holder.borrow_mut() = Some(eng);
        }
        let provider = llm::provider(&local_kind, Some(&local_model), Some(&local_url), false, None)
            .map_err(|e| e.to_string())?;
        let req = llm::ChatRequest {
            system: system
                .unwrap_or("You are a fast local assistant model. Answer concisely and accurately.")
                .to_string(),
            messages: vec![llm::Message::User(prompt.to_string())],
            tools: Vec::new(),
            max_tokens: 2048,
            effort: Some("fast".into()),
            thinking: false,
            cache: false,
        };
        let resp = provider.chat(&req).map_err(|e| e.to_string())?;
        Ok(resp.text)
    })
}

fn resolve_target_spec(
    cfg: &BTreeMap<String, String>,
    target: &llm::router::ModelTarget,
) -> (String, Option<String>, Option<String>, Option<String>) {
    if target.provider.eq_ignore_ascii_case("local") {
        let kind = resolve_local_engine_kind(cfg);
        let model = target
            .model
            .clone()
            .or_else(|| {
                cfg.get("engine.model")
                    .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()).map(str::to_string))
            })
            .or_else(|| Some("local".to_string()));
        let base_url = cfg
            .get("engine.base_url")
            .cloned()
            .or_else(|| Some(llm::defaults::LOCAL_URL.to_string()));
        return (kind, model, base_url, None);
    }

    let named = |k: &str| cfg.get(&format!("providers.{}.{k}", target.provider));
    let (kind, env_key) = match named("kind") {
        Some(k) => (k.clone(), named("env_key").cloned()),
        None => (target.provider.clone(), None),
    };
    let mut model = target.model.clone().or_else(|| named("model").cloned());
    let mut base_url = named("base_url").cloned();
    if is_local_kind(&kind) {
        if model.is_none() {
            model = cfg
                .get("engine.model")
                .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()).map(str::to_string))
                .or_else(|| Some("local".to_string()));
        }
        if base_url.is_none() {
            base_url = cfg
                .get("engine.base_url")
                .cloned()
                .or_else(|| Some(llm::defaults::LOCAL_URL.to_string()));
        }
    }
    (kind, model, base_url, env_key)
}

pub fn build_provider_for_target(
    cfg: &BTreeMap<String, String>,
    workspace_root: &Path,
    cloud_enabled: bool,
    engine_holder: &std::rc::Rc<RefCell<Option<RunningEngine>>>,
    target: &llm::router::ModelTarget,
) -> Result<Box<dyn llm::Provider>, llm::LlmError> {
    let (kind, model, base_url, env_key) = resolve_target_spec(cfg, target);
    if is_local_kind(&kind) {
        let local_url = base_url.as_deref().unwrap_or(llm::defaults::LOCAL_URL);
        if engine_holder.borrow().is_none() {
            let eng = ensure_local_engine(local_url, cfg, workspace_root, &mut |msg| {
                eprintln!("[delegate] {msg}");
            })
            .map_err(|e| llm::LlmError::new(e, None))?;
            *engine_holder.borrow_mut() = Some(eng);
        }
        return llm::provider(&kind, model.as_deref(), Some(local_url), false, None);
    }
    llm::provider(
        &kind,
        model.as_deref(),
        base_url.as_deref(),
        cloud_enabled,
        env_key.as_deref(),
    )
}

fn target_matches_active(
    target: &llm::router::ModelTarget,
    active_name: &str,
    active_kind: &str,
    active_model: Option<&str>,
    cfg: &BTreeMap<String, String>,
) -> bool {
    let target_prov = if target.provider.eq_ignore_ascii_case("local") {
        resolve_local_engine_kind(cfg)
    } else {
        target.provider.clone()
    };
    let prov_same = target_prov.eq_ignore_ascii_case(active_name)
        || target_prov.eq_ignore_ascii_case(active_kind);
    if !prov_same {
        return false;
    }
    match (target.model.as_deref(), active_model) {
        (None, _) => true,
        (Some(tm), Some(am)) => tm == am,
        (Some(tm), None) => {
            let def_m = match active_kind {
                "anthropic" => Some(llm::defaults::ANTHROPIC_MODEL),
                "openai" => Some(llm::defaults::OPENAI_MODEL),
                "gemini" => Some(llm::defaults::GEMINI_MODEL),
                "nim" => Some(llm::defaults::NIM_MODEL),
                _ => None,
            };
            def_m == Some(tm)
        }
    }
}

/// True when at least one configured `[models.roles]` entry differs from the active `(provider, model)`.
pub fn has_distinct_delegate_role(
    cfg: &BTreeMap<String, String>,
    active_name: &str,
    active_kind: &str,
    active_model: Option<&str>,
) -> bool {
    llm::router::RouterConfig::from_config(cfg)
        .roles
        .values()
        .any(|t| !target_matches_active(t, active_name, active_kind, active_model, cfg))
}

/// Build a role-routed `delegate(role, prompt, system?)` handler backed by `llm::router`.
pub fn build_delegate_handler(
    cfg: BTreeMap<String, String>,
    workspace_root: PathBuf,
    cloud_enabled: bool,
    engine_holder: std::rc::Rc<RefCell<Option<RunningEngine>>>,
    on_fallback: Option<Box<dyn Fn(&str, &str, &str)>>,
) -> Box<dyn Fn(&str, &str, Option<&str>) -> Result<String, String>> {
    Box::new(move |role: &str, prompt: &str, system: Option<&str>| {
        let router_cfg = llm::router::RouterConfig::from_config(&cfg);
        let role_l = role.trim().to_ascii_lowercase();
        let mut candidates = router_cfg.candidates_for(&role_l);
        if role_l == "local" && !router_cfg.has_role("local") {
            let local_target = llm::router::ModelTarget {
                provider: "local".into(),
                model: None,
            };
            if !candidates.contains(&local_target) {
                candidates.insert(0, local_target);
            }
        }
        if candidates.is_empty() {
            return Err(format!("unknown or unconfigured delegate role '{}'", role.trim()));
        }

        let is_fast_role = matches!(role_l.as_str(), "local" | "summarizer");
        let req = llm::ChatRequest {
            system: system
                .unwrap_or("You are a delegated specialist model. Answer concisely and accurately.")
                .to_string(),
            messages: vec![llm::Message::User(prompt.to_string())],
            tools: Vec::new(),
            max_tokens: if is_fast_role { 2048 } else { 4096 },
            effort: Some(if is_fast_role { "fast" } else { "medium" }.into()),
            thinking: false,
            cache: false,
        };

        let mut notify = |from: &str, to: &str, reason: &str| {
            if let Some(ref cb) = on_fallback {
                cb(from, to, reason);
            } else {
                eprintln!(
                    "[fallback] {} -> {} ({})",
                    pmem::format::term_safe(from),
                    pmem::format::term_safe(to),
                    pmem::format::term_safe(reason)
                );
            }
        };

        let (resp, _used) = llm::router::route_chat_with(
            &candidates,
            &req,
            |target| build_provider_for_target(&cfg, &workspace_root, cloud_enabled, &engine_holder, target),
            &mut notify,
        )
        .map_err(|e| e.to_string())?;
        Ok(resp.text)
    })
}

/// Check if a target is syntactically valid, references a known provider kind, and is allowed by `cloud_enabled`.
pub fn is_target_valid_and_allowed(
    cfg: &BTreeMap<String, String>,
    target: &llm::router::ModelTarget,
    cloud_enabled: bool,
) -> bool {
    let (kind, model, base_url, env_key) = resolve_target_spec(cfg, target);
    if is_local_kind(&kind) {
        let url = base_url.as_deref().unwrap_or(llm::defaults::LOCAL_URL);
        return llm::http::check_local_url(url).is_ok();
    }
    llm::provider(
        &kind,
        model.as_deref(),
        base_url.as_deref(),
        cloud_enabled,
        env_key.as_deref(),
    )
    .is_ok()
}

/// Route `/compact` summarization through `models.roles.summarizer` (plus `models.fallback.summarizer`)
/// when configured and valid/allowed by `cloud.enabled`. Returns `None` if not configured or disallowed.
pub fn compact_with_summarizer_role(
    cfg: &BTreeMap<String, String>,
    workspace_root: &Path,
    cloud_enabled: bool,
    engine_holder: &std::rc::Rc<RefCell<Option<RunningEngine>>>,
    req: &llm::ChatRequest,
    on_fallback: &mut dyn FnMut(&str, &str, &str),
) -> Option<Result<(llm::ChatResponse, llm::router::ModelTarget), String>> {
    let router_cfg = llm::router::RouterConfig::from_config(cfg);
    let primary = router_cfg.roles.get("summarizer")?;
    if !is_target_valid_and_allowed(cfg, primary, cloud_enabled) {
        return None;
    }
    let candidates: Vec<llm::router::ModelTarget> = router_cfg
        .candidates_for("summarizer")
        .into_iter()
        .filter(|t| is_target_valid_and_allowed(cfg, t, cloud_enabled))
        .collect();
    if candidates.is_empty() {
        return None;
    }
    Some(
        llm::router::route_chat_with(
            &candidates,
            req,
            |target| build_provider_for_target(cfg, workspace_root, cloud_enabled, engine_holder, target),
            on_fallback,
        )
        .map_err(|e| e.to_string()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_local_kinds_and_skips_secondary_shards() {
        assert!(is_local_kind("llama-server"));
        assert!(is_local_kind("strata-poly"));
        assert!(!is_local_kind("nim"));

        let scratch = tools::test_scratch_dir("pcli_engine_model_test");
        let _ = fs::remove_dir_all(&scratch);
        fs::create_dir_all(&scratch).unwrap();
        fs::write(scratch.join("big-00002-of-00002.gguf"), b"shard2").unwrap();
        fs::write(scratch.join("big-00001-of-00002.gguf"), b"shard1-longer").unwrap();
        fs::write(scratch.join("small.gguf"), b"ok").unwrap();

        let mut found = Vec::new();
        collect_gguf(&scratch, 1, &mut found);
        found.sort_by_key(|(sz, _)| *sz);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].1.file_name().unwrap().to_str().unwrap(), "small.gguf");
        assert_eq!(found[1].1.file_name().unwrap().to_str().unwrap(), "big-00001-of-00002.gguf");

        let _ = fs::remove_dir_all(&scratch);
    }

    fn serve_http_once(status: u16, reply: &str) -> (String, std::thread::JoinHandle<String>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let reply = reply.to_string();
        let h = std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut buf = Vec::new();
            let mut tmp = [0u8; 4096];
            let (head, body_start) = loop {
                let n = s.read(&mut tmp).unwrap();
                buf.extend_from_slice(&tmp[..n]);
                if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    break (String::from_utf8_lossy(&buf[..i]).into_owned(), i + 4);
                }
                assert!(n > 0);
            };
            let len: usize = head
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim().eq_ignore_ascii_case("content-length").then(|| v.trim().parse().ok()).flatten()
                })
                .unwrap_or(0);
            while buf.len() < body_start + len {
                let n = s.read(&mut tmp).unwrap();
                assert!(n > 0);
                buf.extend_from_slice(&tmp[..n]);
            }
            let body = String::from_utf8_lossy(&buf[body_start..body_start + len]).into_owned();
            let resp = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                reply.len()
            );
            s.write_all(resp.as_bytes()).unwrap();
            body
        });
        (url, h)
    }

    #[test]
    fn resolve_local_engine_kind_and_distinct_roles() {
        let mut cfg = BTreeMap::new();
        assert_eq!(resolve_local_engine_kind(&cfg), "llama-server");

        cfg.insert("defaults.provider".into(), "strata-poly".into());
        assert_eq!(resolve_local_engine_kind(&cfg), "strata-poly");

        cfg.insert("engine.kind".into(), "llama-server".into());
        assert_eq!(resolve_local_engine_kind(&cfg), "llama-server");

        cfg.insert("engine.kind".into(), "strata-poly".into());
        assert_eq!(resolve_local_engine_kind(&cfg), "strata-poly");

        let mut role_cfg = BTreeMap::new();
        role_cfg.insert("models.roles.coder".into(), "anthropic:claude-opus-5-5".into());
        assert!(!has_distinct_delegate_role(&role_cfg, "anthropic", "anthropic", None));
        assert!(!has_distinct_delegate_role(
            &role_cfg,
            "anthropic",
            "anthropic",
            Some("claude-opus-5-5")
        ));
        assert!(has_distinct_delegate_role(
            &role_cfg,
            "anthropic",
            "anthropic",
            Some("claude-sonnet-5-5")
        ));
        assert!(has_distinct_delegate_role(&role_cfg, "llama-server", "llama-server", None));
    }

    #[test]
    fn delegate_handler_and_summarizer_route_with_fallback() {
        let _guard = crate::home::env_lock();
        let prev = std::env::var("PCLI_ROUTER_TEST_KEY").ok();
        std::env::set_var("PCLI_ROUTER_TEST_KEY", "sk-router-test-1234");

        let (url_a, h_a) = serve_http_once(500, r#"{"error":{"message":"upstream busy"}}"#);
        let (url_b, h_b) = serve_http_once(
            200,
            r#"{"choices":[{"message":{"content":"summarized ok"},"finish_reason":"stop"}]}"#,
        );

        let mut cfg = BTreeMap::new();
        cfg.insert("providers.mock_a.kind".into(), "openai".into());
        cfg.insert("providers.mock_a.base_url".into(), url_a);
        cfg.insert("providers.mock_a.env_key".into(), "PCLI_ROUTER_TEST_KEY".into());
        cfg.insert("providers.mock_a.model".into(), "gpt-5".into());

        cfg.insert("providers.mock_b.kind".into(), "openai".into());
        cfg.insert("providers.mock_b.base_url".into(), url_b);
        cfg.insert("providers.mock_b.env_key".into(), "PCLI_ROUTER_TEST_KEY".into());
        cfg.insert("providers.mock_b.model".into(), "o4-mini".into());

        cfg.insert("models.roles.summarizer".into(), "mock_a".into());
        cfg.insert("models.fallback.summarizer".into(), "mock_b".into());

        let holder = std::rc::Rc::new(RefCell::new(None));
        let ws = tools::test_scratch_dir("pcli_delegate_router");
        let _ = fs::create_dir_all(&ws);

        // Cloud disabled -> summarizer is not allowed -> compact_with_summarizer_role returns None
        let req = llm::ChatRequest {
            system: "sys".into(),
            messages: vec![llm::Message::User("compact this".into())],
            tools: Vec::new(),
            max_tokens: 256,
            effort: Some("fast".into()),
            thinking: false,
            cache: false,
        };
        assert!(compact_with_summarizer_role(&cfg, &ws, false, &holder, &req, &mut |_, _, _| {}).is_none());

        // Cloud enabled -> delegate routes through mock_a (500) -> falls back to mock_b (200)
        let fb_events = std::rc::Rc::new(RefCell::new(Vec::new()));
        let fb_ref = std::rc::Rc::clone(&fb_events);
        let handler = build_delegate_handler(
            cfg.clone(),
            ws.clone(),
            true,
            std::rc::Rc::clone(&holder),
            Some(Box::new(move |from, to, reason| {
                fb_ref.borrow_mut().push((from.to_string(), to.to_string(), reason.to_string()));
            })),
        );
        let out = handler("summarizer", "hello", None).unwrap();
        assert_eq!(out, "summarized ok");
        let _ = h_a.join().unwrap();
        let _ = h_b.join().unwrap();
        assert_eq!(fb_events.borrow().len(), 1);
        assert_eq!(fb_events.borrow()[0].0, "mock_a");
        assert_eq!(fb_events.borrow()[0].1, "mock_b");

        match prev {
            Some(v) => std::env::set_var("PCLI_ROUTER_TEST_KEY", v),
            None => std::env::remove_var("PCLI_ROUTER_TEST_KEY"),
        }
        let _ = fs::remove_dir_all(&ws);
    }
}
