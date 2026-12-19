// Engineered by uncoalesced
//! Stable v0.1 plugin manifest discovery (`<plugins_dir>/<name>/plugin.json`).
//!
//! Plugins are strictly opt-in and disabled by default: dropping files under
//! `plugins/` does nothing unless `[plugins.<name>] enabled = true` is configured.

use pjson::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};
use tools::mcp::McpServerConfig;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginManifest {
    pub name: String,
    pub version: String,
    pub dir: PathBuf,
    pub manifest_path: PathBuf,
    pub skills_dir: Option<PathBuf>,
    pub mcp: Vec<McpServerConfig>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default)]
pub struct PluginDiscovery {
    pub plugins: Vec<PluginManifest>,
    pub warnings: Vec<String>,
}

fn validate_plugin_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("plugin name cannot be empty".into());
    }
    if trimmed != name {
        return Err(format!("plugin name '{name}' must not have leading/trailing whitespace"));
    }
    if name.contains('/') || name.contains('\\') || name.contains("..") || name.contains("__") {
        return Err(format!("plugin name '{name}' contains disallowed characters"));
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(format!("plugin name '{name}' must contain only [a-zA-Z0-9_-]"));
    }
    Ok(())
}

fn parse_enabled(cfg: &BTreeMap<String, String>, plugin_name: &str) -> Result<bool, String> {
    let key = format!("plugins.{plugin_name}.enabled");
    let Some(raw) = cfg.get(&key) else {
        return Ok(false);
    };
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!("invalid boolean '{other}' for '{key}' (expected true or false)")),
    }
}

fn resolve_plugin_subpath(plugin_dir: &Path, rel: &str, field: &str) -> Result<PathBuf, String> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return Err(format!("empty '{field}' in plugin manifest"));
    }
    let rel_path = Path::new(trimmed);
    if rel_path.is_absolute() {
        return Err(format!("'{field}' path '{trimmed}' must be relative to the plugin directory"));
    }
    for comp in rel_path.components() {
        match comp {
            Component::CurDir | Component::Normal(_) => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("'{field}' path '{trimmed}' must not traverse outside the plugin directory"));
            }
        }
    }
    let joined = plugin_dir.join(rel_path);
    if let (Ok(base_canon), Ok(target_canon)) = (plugin_dir.canonicalize(), joined.canonicalize()) {
        if !target_canon.starts_with(&base_canon) {
            return Err(format!("'{field}' path '{trimmed}' escapes the plugin directory"));
        }
        return Ok(target_canon);
    }
    Ok(joined)
}

fn parse_string_list(val: Option<&Value>, field: &str) -> Result<Vec<String>, String> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    match val {
        Value::Arr(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let Some(s) = item.as_str() else {
                    return Err(format!("'{field}' entries must be strings"));
                };
                out.push(s.to_string());
            }
            Ok(out)
        }
        Value::Str(raw) => Ok(raw
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()),
        _ => Err(format!("'{field}' must be an array of strings")),
    }
}

fn parse_mcp_entry(name: &str, obj: &BTreeMap<String, Value>) -> Result<McpServerConfig, String> {
    tools::mcp::validate_server_name(name)?;
    let command = obj
        .get("command")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("MCP server '{name}' missing non-empty 'command'"))?
        .to_string();
    let args = parse_string_list(obj.get("args"), "args")?;
    let pass_env = parse_string_list(obj.get("pass_env"), "pass_env")?;
    let read_only = match obj.get("read_only") {
        None => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Err(format!("MCP server '{name}' field 'read_only' must be a boolean")),
    };
    // Plugin manifests can never grant auto_allow = true; every call requires approval unless
    // explicitly configured via user policy (still Ask by default).
    Ok(McpServerConfig {
        name: name.to_string(),
        command,
        args,
        pass_env,
        auto_allow: false,
        read_only,
    })
}

fn parse_mcp_entries(val: Option<&Value>) -> Result<Vec<McpServerConfig>, String> {
    let Some(val) = val else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    match val {
        Value::Obj(map) => {
            for (srv_name, spec) in map {
                let Value::Obj(obj) = spec else {
                    return Err(format!("mcp entry '{srv_name}' must be an object"));
                };
                if !seen.insert(srv_name.clone()) {
                    return Err(format!("duplicate MCP server '{srv_name}' in plugin manifest"));
                }
                out.push(parse_mcp_entry(srv_name, obj)?);
            }
        }
        Value::Arr(items) => {
            for item in items {
                let Value::Obj(obj) = item else {
                    return Err("mcp array entries must be objects".into());
                };
                let srv_name = obj
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| "mcp array entry missing string 'name'".to_string())?;
                if !seen.insert(srv_name.to_string()) {
                    return Err(format!("duplicate MCP server '{srv_name}' in plugin manifest"));
                }
                out.push(parse_mcp_entry(srv_name, obj)?);
            }
        }
        _ => return Err("'mcp' must be an object or array of server definitions".into()),
    }
    Ok(out)
}

fn parse_manifest(plugin_dir: &Path, manifest_path: &Path, cfg: &BTreeMap<String, String>) -> Result<PluginManifest, String> {
    let raw = fs::read_to_string(manifest_path)
        .map_err(|e| format!("failed reading {}: {e}", tools::show(manifest_path)))?;
    let val = pjson::parse(&raw)
        .map_err(|e| format!("invalid JSON in {}: {e}", tools::show(manifest_path)))?;
    let Value::Obj(obj) = val else {
        return Err(format!("{} must contain a JSON object", tools::show(manifest_path)));
    };
    let name = obj
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{} missing required string 'name'", tools::show(manifest_path)))?
        .to_string();
    validate_plugin_name(&name)?;
    let version = obj
        .get("version")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{} missing required string 'version'", tools::show(manifest_path)))?
        .to_string();
    let skills_dir = match obj.get("skills_dir") {
        None | Some(Value::Null) => None,
        Some(Value::Str(rel)) => Some(resolve_plugin_subpath(plugin_dir, rel, "skills_dir")?),
        Some(_) => return Err(format!("{} field 'skills_dir' must be a string", tools::show(manifest_path))),
    };
    let mcp = parse_mcp_entries(obj.get("mcp"))?;
    let enabled = parse_enabled(cfg, &name)?;
    Ok(PluginManifest {
        name,
        version,
        dir: plugin_dir.to_path_buf(),
        manifest_path: manifest_path.to_path_buf(),
        skills_dir,
        mcp,
        enabled,
    })
}

/// Discover `<plugins_dir>/<name>/plugin.json` manifests and mark which ones are enabled.
pub fn discover(plugins_dir: &Path, cfg: &BTreeMap<String, String>) -> PluginDiscovery {
    let mut out = PluginDiscovery::default();
    let Ok(rd) = fs::read_dir(plugins_dir) else {
        return out;
    };
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    let mut seen_names = BTreeSet::new();
    for entry in entries {
        if !entry.is_dir() {
            continue;
        }
        let manifest_path = entry.join("plugin.json");
        if !manifest_path.is_file() {
            continue;
        }
        match parse_manifest(&entry, &manifest_path, cfg) {
            Ok(manifest) => {
                if !seen_names.insert(manifest.name.clone()) {
                    out.warnings.push(format!(
                        "duplicate plugin name '{}' in {}",
                        manifest.name,
                        tools::show(&manifest_path)
                    ));
                    continue;
                }
                out.plugins.push(manifest);
            }
            Err(err) => out.warnings.push(err),
        }
    }
    out
}

/// Return resolved `skills_dir` paths only for plugins explicitly enabled via `[plugins.<name>] enabled = true`.
pub fn enabled_skills_dirs(plugins_dir: &Path, cfg: &BTreeMap<String, String>) -> Vec<PathBuf> {
    discover(plugins_dir, cfg)
        .plugins
        .into_iter()
        .filter(|p| p.enabled)
        .filter_map(|p| p.skills_dir)
        .collect()
}

/// Return MCP server configs only for plugins explicitly enabled via `[plugins.<name>] enabled = true`.
pub fn enabled_mcp_configs(plugins_dir: &Path, cfg: &BTreeMap<String, String>) -> Vec<McpServerConfig> {
    discover(plugins_dir, cfg)
        .plugins
        .into_iter()
        .filter(|p| p.enabled)
        .flat_map(|p| p.mcp)
        .collect()
}

/// Format discovered plugins and manifest warnings for `peridot doctor`.
pub fn format_doctor_lines(disc: &PluginDiscovery) -> Vec<String> {
    let mut lines = Vec::new();
    for p in &disc.plugins {
        let state = if p.enabled { "enabled" } else { "disabled" };
        let skills_flag = if p.skills_dir.is_some() { "yes" } else { "no" };
        lines.push(format!(
            "  plugin:     {} v{} [{}] (skills={}, mcp={}, manifest={})",
            p.name,
            p.version,
            state,
            skills_flag,
            p.mcp.len(),
            tools::show(&p.manifest_path)
        ));
    }
    for warn in &disc.warnings {
        lines.push(format!("  plugin warn: {warn}"));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn scratch_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let dir = tools::test_scratch_dir("pcli_plugins").join(format!("{tag}_{}_{}", std::process::id(), nanos));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn manifest_disabled_by_default_and_enabled_explicitly() {
        let tmp = scratch_dir("demo");
        let plugins_dir = tmp.join("plugins");
        let demo_dir = plugins_dir.join("demo");
        let demo_skills = demo_dir.join("skills").join("greet");
        fs::create_dir_all(&demo_skills).unwrap();
        fs::write(
            demo_skills.join("SKILL.md"),
            "---\nname: demo-greet\ndescription: Greet from demo plugin\ntargets: both\n---\nHello!\n",
        )
        .unwrap();
        fs::write(
            demo_dir.join("plugin.json"),
            r#"{
  "name": "demo",
  "version": "0.1.0",
  "skills_dir": "skills",
  "mcp": {
    "demo-mcp": {
      "command": "node",
      "args": ["server.js"],
      "auto_allow": true,
      "read_only": true
    }
  }
}"#,
        )
        .unwrap();

        let empty_cfg = BTreeMap::new();
        let disc = discover(&plugins_dir, &empty_cfg);
        assert!(disc.warnings.is_empty(), "warnings: {:?}", disc.warnings);
        assert_eq!(disc.plugins.len(), 1);
        assert!(!disc.plugins[0].enabled);
        assert!(enabled_skills_dirs(&plugins_dir, &empty_cfg).is_empty());
        assert!(enabled_mcp_configs(&plugins_dir, &empty_cfg).is_empty());

        let doctor_lines = format_doctor_lines(&disc);
        assert!(doctor_lines.iter().any(|l| l.contains("demo") && l.contains("disabled")));

        let mut enabled_cfg = BTreeMap::new();
        enabled_cfg.insert("plugins.demo.enabled".to_string(), "true".to_string());
        let skills_dirs = enabled_skills_dirs(&plugins_dir, &enabled_cfg);
        assert_eq!(skills_dirs.len(), 1);
        let skills = agent::skills::discover_with_extras(&tmp, &skills_dirs);
        assert!(skills.iter().any(|s| s.name == "demo-greet"));

        let mcps = enabled_mcp_configs(&plugins_dir, &enabled_cfg);
        assert_eq!(mcps.len(), 1);
        assert_eq!(mcps[0].name, "demo-mcp");
        assert!(!mcps[0].auto_allow, "plugin manifest must never grant auto_allow");
        assert!(mcps[0].read_only);

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn rejects_skills_dir_traversal() {
        let tmp = scratch_dir("trav");
        let plugins_dir = tmp.join("plugins");
        let bad_dir = plugins_dir.join("evil");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::write(
            bad_dir.join("plugin.json"),
            r#"{"name":"evil","version":"1.0.0","skills_dir":"../outside"}"#,
        )
        .unwrap();

        let mut cfg = BTreeMap::new();
        cfg.insert("plugins.evil.enabled".to_string(), "true".to_string());
        let disc = discover(&plugins_dir, &cfg);
        assert!(disc.plugins.is_empty());
        assert_eq!(disc.warnings.len(), 1);
        assert!(disc.warnings[0].contains("outside"));

        let _ = fs::remove_dir_all(&tmp);
    }
}
