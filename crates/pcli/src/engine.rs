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

pub fn is_local_kind(kind: &str) -> bool {
    matches!(kind, "llama-server" | "strata-poly")
}

pub fn resolve_local_engine_kind(cfg: &BTreeMap<String, String>) -> String {
    if let Some(k) = cfg.get("engine.kind").map(|s| s.trim()).filter(|k| is_local_kind(k)) {
        return k.to_string();
    }
    if let Some(k) = cfg.get("defaults.provider").map(|s| s.trim()).filter(|k| is_local_kind(k)) {
        return k.to_string();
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

    status_cb(&format!(
        "Loading {model_name} into VRAM and starting llama-server on {base_url}..."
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
        .args(["-ngl", ngl, "--ctx-size", ctx_size, "--jinja"])
        .stdin(Stdio::null())
        .stdout(Stdio::from(out_log))
        .stderr(Stdio::from(err_log));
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
        };
        let resp = provider.chat(&req).map_err(|e| e.to_string())?;
        Ok(resp.text)
    })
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

    #[test]
    fn resolves_configured_local_engine_kind() {
        let empty = BTreeMap::new();
        assert_eq!(resolve_local_engine_kind(&empty), "llama-server");

        let mut cfg = BTreeMap::new();
        cfg.insert("defaults.provider".into(), "strata-poly".into());
        assert_eq!(resolve_local_engine_kind(&cfg), "strata-poly");

        cfg.insert("engine.kind".into(), "llama-server".into());
        assert_eq!(resolve_local_engine_kind(&cfg), "llama-server");

        cfg.insert("engine.kind".into(), "strata-poly".into());
        assert_eq!(resolve_local_engine_kind(&cfg), "strata-poly");
    }
}
