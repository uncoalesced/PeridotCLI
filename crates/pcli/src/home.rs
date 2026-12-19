// Engineered by uncoalesced
//! Unified `.prdt` home layout (`%USERPROFILE%\.prdt` or `$HOME/.prdt`, overridable via `PERIDOT_HOME`).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Root `.prdt` directory: `PERIDOT_HOME` if set, else `%USERPROFILE%\.prdt` / `$HOME/.prdt`.
pub fn prdt_home() -> PathBuf {
    if let Ok(v) = std::env::var("PERIDOT_HOME") {
        let t = v.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    let user_root = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(user_root).join(".prdt")
}

pub fn config_path() -> PathBuf {
    if let Ok(v) = std::env::var("PERIDOT_CLI_CONFIG") {
        let t = v.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    prdt_home().join("config.toml")
}

/// Config path to read: `PERIDOT_CLI_CONFIG`, then `<prdt_home>/config.toml`, then legacy `%APPDATA%\peridot-cli\config.toml`.
pub fn read_config_path() -> PathBuf {
    if let Ok(v) = std::env::var("PERIDOT_CLI_CONFIG") {
        let t = v.trim();
        if !t.is_empty() {
            return PathBuf::from(t);
        }
    }
    let primary = prdt_home().join("config.toml");
    if primary.is_file() {
        return primary;
    }
    if let Ok(appdata) = std::env::var("APPDATA") {
        let legacy = PathBuf::from(appdata).join("peridot-cli").join("config.toml");
        if legacy.is_file() {
            return legacy;
        }
    }
    primary
}

pub fn skills_dir() -> PathBuf {
    prdt_home().join("skills")
}

pub fn plugins_dir() -> PathBuf {
    prdt_home().join("plugins")
}

pub fn themes_dir() -> PathBuf {
    prdt_home().join("themes")
}

pub fn memory_dir() -> PathBuf {
    prdt_home().join("memory")
}

pub fn tmp_dir() -> PathBuf {
    prdt_home().join("tmp")
}

pub fn memories_dir() -> PathBuf {
    prdt_home().join("memories")
}

pub fn heart_path() -> PathBuf {
    prdt_home().join("HEART.md")
}

pub fn mind_path() -> PathBuf {
    memories_dir().join("MIND.md")
}

pub fn user_profile_path() -> PathBuf {
    prdt_home().join("USER.md")
}

pub fn trusted_workspaces_path() -> PathBuf {
    prdt_home().join("trusted_workspaces.txt")
}

fn normalize_workspace_key(path: &Path) -> String {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let shown = tools::show(&canon);
    let trimmed = if shown.len() > 3 {
        shown.trim_end_matches(['/', '\\'])
    } else {
        shown.as_str()
    };
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

pub fn is_user_home_dir(path: &Path) -> bool {
    let target = normalize_workspace_key(path);
    for var in ["USERPROFILE", "HOME"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() && normalize_workspace_key(Path::new(trimmed)) == target {
                return true;
            }
        }
    }
    false
}

pub fn is_workspace_trusted(path: &Path) -> bool {
    if std::env::var("PERIDOT_TRUST_WORKSPACE")
        .ok()
        .is_some_and(|v| v.trim() == "1" || v.trim().eq_ignore_ascii_case("true"))
    {
        return true;
    }
    if is_user_home_dir(path) {
        return true;
    }
    let key = normalize_workspace_key(path);
    let Ok(raw) = fs::read_to_string(trusted_workspaces_path()) else {
        return false;
    };
    raw.lines().any(|line| line.trim() == key)
}

pub fn trust_workspace(path: &Path) -> Result<(), String> {
    let key = normalize_workspace_key(path);
    let trust_file = trusted_workspaces_path();
    let mut lines: Vec<String> = fs::read_to_string(&trust_file)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();
    if lines.iter().any(|l| l == &key) {
        return Ok(());
    }
    lines.push(key);
    let mut body = lines.join("\n");
    body.push('\n');
    tools::write_atomic(&trust_file, body.as_bytes())
}

/// Ensure `<prdt_home>/{skills,plugins,memory,memories,sessions,tmp}` exist.
pub fn ensure_layout() -> Result<PathBuf, String> {
    let root = prdt_home();
    for sub in ["skills", "plugins", "memory", "memories", "sessions", "tmp"] {
        let d = root.join(sub);
        fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", tools::show(&d)))?;
    }
    Ok(root)
}

fn is_forbidden_config_key(full_key: &str) -> bool {
    let leaf = full_key.rsplit('.').next().unwrap_or(full_key).to_ascii_lowercase();
    if matches!(leaf.as_str(), "max_tokens" | "small_bypass_tokens") {
        return false;
    }
    leaf.contains("api_key") || leaf.contains("secret") || leaf.contains("token")
}

fn escape_toml_str(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Write grouped `[section]` TOML to `config_path()`. Never writes plain-text API keys/secrets.
pub fn write_config(cfg: &BTreeMap<String, String>) -> Result<PathBuf, String> {
    let path = config_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", tools::show(parent)))?;
    }

    let mut sections: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (k, v) in cfg {
        if is_forbidden_config_key(k) {
            return Err(format!("refusing to write secret-like key '{k}' into config.toml"));
        }
        if let Some((sec, key)) = k.split_once('.') {
            sections
                .entry(sec.to_string())
                .or_default()
                .push((key.to_string(), v.clone()));
        } else {
            sections
                .entry(String::new())
                .or_default()
                .push((k.clone(), v.clone()));
        }
    }

    let mut out = String::from("# Peridot CLI configuration (zero telemetry; API keys stay in env vars)\n");
    if let Some(top) = sections.remove("") {
        for (k, v) in top {
            out.push_str(&format!("{k} = \"{}\"\n", escape_toml_str(&v)));
        }
        out.push('\n');
    }
    for (sec, items) in sections {
        out.push_str(&format!("[{sec}]\n"));
        for (k, v) in items {
            let trimmed = v.trim();
            if trimmed == "true" || trimmed == "false" || (!trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit())) {
                out.push_str(&format!("{k} = {trimmed}\n"));
            } else {
                out.push_str(&format!("{k} = \"{}\"\n", escape_toml_str(&v)));
            }
        }
        out.push('\n');
    }

    tools::write_atomic(&path, out.as_bytes())?;
    Ok(path)
}

#[cfg(test)]
pub(crate) fn env_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prdt_home_respects_env_and_refuses_secrets() {
        let _guard = env_lock();
        let scratch = tools::test_scratch_dir("pcli_home_test");
        let _ = fs::remove_dir_all(&scratch);

        let prev_home = std::env::var("PERIDOT_HOME").ok();
        let prev_cfg = std::env::var("PERIDOT_CLI_CONFIG").ok();
        std::env::set_var("PERIDOT_HOME", &scratch);
        std::env::remove_var("PERIDOT_CLI_CONFIG");

        let root = ensure_layout().unwrap();
        assert_eq!(root, scratch);
        assert!(skills_dir().is_dir());
        assert!(plugins_dir().is_dir());
        assert!(memory_dir().is_dir());
        assert!(memories_dir().is_dir());
        assert!(root.join("sessions").is_dir());
        assert!(tmp_dir().is_dir());

        let mut bad = BTreeMap::new();
        bad.insert("defaults.api_key".into(), "secret".into());
        assert!(write_config(&bad).unwrap_err().contains("secret-like key"));

        let mut good = BTreeMap::new();
        good.insert("defaults.provider".into(), "nim".into());
        good.insert("cloud.enabled".into(), "true".into());
        good.insert("memory.small_bypass_tokens".into(), "6000".into());
        let p = write_config(&good).unwrap();
        let raw = fs::read_to_string(&p).unwrap();
        assert!(raw.contains("[defaults]") && raw.contains("provider = \"nim\""));
        assert!(raw.contains("enabled = true") && raw.contains("small_bypass_tokens = 6000"));

        if let Some(v) = prev_home { std::env::set_var("PERIDOT_HOME", v); } else { std::env::remove_var("PERIDOT_HOME"); }
        if let Some(v) = prev_cfg { std::env::set_var("PERIDOT_CLI_CONFIG", v); } else { std::env::remove_var("PERIDOT_CLI_CONFIG"); }
        let _ = fs::remove_dir_all(scratch);
    }

    #[test]
    fn workspace_trust_respects_home_dir_and_persists_once() {
        let _guard = env_lock();
        let scratch = tools::test_scratch_dir("pcli_trust_test");
        let _ = fs::remove_dir_all(&scratch);
        let home_dir = scratch.join("home");
        let repo_dir = scratch.join("repo");
        fs::create_dir_all(&home_dir).unwrap();
        fs::create_dir_all(&repo_dir).unwrap();

        let prev_home = std::env::var("PERIDOT_HOME").ok();
        let prev_userprofile = std::env::var("USERPROFILE").ok();
        let prev_trust = std::env::var("PERIDOT_TRUST_WORKSPACE").ok();
        std::env::set_var("PERIDOT_HOME", scratch.join(".prdt"));
        std::env::set_var("USERPROFILE", &home_dir);
        std::env::remove_var("PERIDOT_TRUST_WORKSPACE");

        assert!(is_workspace_trusted(&home_dir));
        assert!(!is_workspace_trusted(&repo_dir));

        trust_workspace(&repo_dir).unwrap();
        trust_workspace(&repo_dir).unwrap();
        assert!(is_workspace_trusted(&repo_dir));
        let stored = fs::read_to_string(trusted_workspaces_path()).unwrap();
        assert_eq!(stored.lines().count(), 1);

        if let Some(v) = prev_home { std::env::set_var("PERIDOT_HOME", v); } else { std::env::remove_var("PERIDOT_HOME"); }
        if let Some(v) = prev_userprofile { std::env::set_var("USERPROFILE", v); } else { std::env::remove_var("USERPROFILE"); }
        if let Some(v) = prev_trust { std::env::set_var("PERIDOT_TRUST_WORKSPACE", v); } else { std::env::remove_var("PERIDOT_TRUST_WORKSPACE"); }
        let _ = fs::remove_dir_all(&scratch);
    }
}
