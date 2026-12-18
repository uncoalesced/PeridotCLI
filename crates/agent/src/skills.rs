// Engineered by uncoalesced
//! Skill discovery and local/cloud prompt catalog budgeting.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillMeta {
    pub name: String,
    pub description: String,
    pub targets: String,
    pub path: PathBuf,
}

fn parse_frontmatter(text: &str, fallback_name: &str, path: PathBuf) -> Option<SkillMeta> {
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    if lines.next()?.trim() != "---" {
        return None;
    }
    let mut name = fallback_name.to_string();
    let mut description = String::new();
    let mut targets = "both".to_string();
    let mut closed = false;
    for line in lines {
        let trimmed = line.trim();
        if trimmed == "---" {
            closed = true;
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let val = v.trim().trim_matches('"').trim_matches('\'').to_string();
            match k.trim() {
                "name" if !val.is_empty() => name = val,
                "description" => description = val,
                "targets" if !val.is_empty() => targets = val.to_ascii_lowercase(),
                _ => {}
            }
        }
    }
    if !closed || description.is_empty() {
        return None;
    }
    if !matches!(targets.as_str(), "both" | "local" | "cloud") {
        targets = "both".to_string();
    }
    Some(SkillMeta { name, description, targets, path })
}

fn scan_dir(dir: &Path, out: &mut BTreeMap<String, SkillMeta>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    let usage = crate::learning::load_usage_map(dir);
    let now = crate::learning::now_secs();
    let mut entries: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    entries.sort();
    for entry in entries {
        if !entry.is_dir() {
            continue;
        }
        let skill_file = entry.join("SKILL.md");
        if !skill_file.is_file() {
            continue;
        }
        let fallback = entry.file_name().and_then(|n| n.to_str()).unwrap_or("skill");
        if let Ok(text) = fs::read_to_string(&skill_file) {
            if let Some(meta) = parse_frontmatter(&text, fallback, skill_file) {
                if usage
                    .get(&meta.name)
                    .is_some_and(|u| crate::learning::effective_skill_state(u, now) == "archived")
                {
                    continue;
                }
                out.entry(meta.name.clone()).or_insert(meta);
            }
        }
    }
}

/// Discover skills from `<root>/skills/*/SKILL.md`, then each dir in `extra_dirs/*/SKILL.md`.
/// Project-local skills win on name collisions, followed by earlier `extra_dirs`.
pub fn discover_with_extras(root: &Path, extra_dirs: &[PathBuf]) -> Vec<SkillMeta> {
    let mut map = BTreeMap::new();
    scan_dir(&root.join("skills"), &mut map);
    for extra in extra_dirs {
        scan_dir(extra, &mut map);
    }
    map.into_values().collect()
}

/// Discover skills from `<root>/skills/*/SKILL.md`, then optional `extra_dir/*/SKILL.md`.
/// Project-local skills win on name collisions.
pub fn discover(root: &Path, extra_dir: Option<&Path>) -> Vec<SkillMeta> {
    match extra_dir {
        Some(extra) => discover_with_extras(root, &[extra.to_path_buf()]),
        None => discover_with_extras(root, &[]),
    }
}

/// Format matching skills into a prompt catalog capped for local (~1500 chars) or cloud (~6000 chars).
pub fn format_catalog(skills: &[SkillMeta], is_local: bool) -> String {
    let cap = if is_local { 1500 } else { 6000 };
    let want = if is_local { "local" } else { "cloud" };
    let mut lines = Vec::new();
    let mut used = 0usize;
    for s in skills {
        if s.targets != "both" && s.targets != want {
            continue;
        }
        let line = format!("- {}: {} (read `{}`)", s.name, s.description, tools::show(&s.path));
        if used + line.len() + 1 > cap {
            break;
        }
        used += line.len() + 1;
        lines.push(line);
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discover_filters_targets_and_budgets_by_provider_kind() {
        let scratch = &tools::test_scratch_dir("agent_skills_test");
        let _ = fs::remove_dir_all(scratch);
        let ws = scratch.join("ws");
        let extra = scratch.join("global");
        fs::create_dir_all(ws.join("skills").join("shared")).unwrap();
        fs::create_dir_all(ws.join("skills").join("cloud-only")).unwrap();
        fs::create_dir_all(extra.join("local-only")).unwrap();

        fs::write(
            ws.join("skills").join("shared").join("SKILL.md"),
            "---\nname: shared\ndescription: Works everywhere\ntargets: both\n---\nBody\n",
        )
        .unwrap();
        fs::write(
            ws.join("skills").join("cloud-only").join("SKILL.md"),
            "---\nname: cloud-only\ndescription: Cloud orchestration skill\ntargets: cloud\n---\nBody\n",
        )
        .unwrap();
        fs::write(
            extra.join("local-only").join("SKILL.md"),
            "---\nname: local-only\ndescription: Local VRAM tuning\ntargets: local\n---\nBody\n",
        )
        .unwrap();

        let found = discover(&ws, Some(&extra));
        assert_eq!(found.len(), 3);

        let local_cat = format_catalog(&found, true);
        assert!(local_cat.contains("shared"));
        assert!(local_cat.contains("local-only"));
        assert!(!local_cat.contains("cloud-only"));

        let cloud_cat = format_catalog(&found, false);
        assert!(cloud_cat.contains("shared"));
        assert!(cloud_cat.contains("cloud-only"));
        assert!(!cloud_cat.contains("local-only"));

        let _ = fs::remove_dir_all(scratch);
    }
}
