// Engineered by uncoalesced
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use crate::store::{
    check_module_freshness_cached, read_ledger, write_atomic, LedgerEntry, Freshness,
};
use crate::write::{write_module, WriteModuleReq};
use crate::indexer::GraphData;
use crate::root::path_is_under;

pub fn agents_md_block() -> &'static str {
    r#"<!-- pmem:start -->
## Peridot Memory Protocol

Before editing or answering questions in this repository, agents **MUST** run:
```bash
peridot memory
```
Before editing any file, run:
```bash
peridot memory focus <path>
```
After making major decisions, fixing bugs, or discovering gotchas, record your learnings:
```bash
peridot memory record
```
<!-- pmem:end -->"#
}

pub fn upsert_agents_md(root: &Path) -> Result<bool, String> {
    let path = root.join("AGENTS.md");
    let block = agents_md_block();

    let content = if path.exists() {
        fs::read_to_string(&path).map_err(|e| e.to_string())?
    } else {
        String::new()
    };

    let start_tag = "<!-- pmem:start -->";
    let end_tag = "<!-- pmem:end -->";

    let new_content = if let Some(start_idx) = content.find(start_tag) {
        if let Some(end_idx) = content.find(end_tag) {
            let end_pos = end_idx + end_tag.len();
            let mut updated = content[..start_idx].to_string();
            updated.push_str(block);
            updated.push_str(&content[end_pos..]);
            updated
        } else {
            let mut updated = content[..start_idx].to_string();
            updated.push_str(block);
            updated
        }
    } else {
        if content.is_empty() {
            block.to_string()
        } else {
            let mut updated = content.clone();
            if !updated.ends_with('\n') {
                updated.push('\n');
            }
            if !updated.ends_with("\n\n") {
                updated.push('\n');
            }
            updated.push_str(block);
            updated
        }
    };

    if new_content == content {
        Ok(false)
    } else {
        write_atomic(&path, new_content.as_bytes())?;
        Ok(true)
    }
}

pub fn memory_skill_md() -> &'static str {
    r#"---
name: memory
description: Peridot Memory Engine workflow for agents to inspect repository state, check freshness, index dirty communities, and record learnings.
---

# Peridot Memory Skill

Agents working in a Peridot repository must utilize the memory engine to stay synchronized with the codebase.

## Workflow

1. **Session Start**: Run `peridot memory` to inspect repository health, active modules, and dirty communities.
2. **Before Editing**: Run `peridot memory focus <path>` to load context relevant to the files you intend to modify.
3. **Index Dirty Communities**: Run `peridot memory index --dirty` to regenerate outdated modules.
4. **Record Learnings**: Use `peridot memory record` or pipe JSONL facts into `peridot memory ingest`.
"#
}

pub fn write_memory_skill(dir: &Path) -> Result<PathBuf, String> {
    let path = dir.join("SKILL.md");
    let content = memory_skill_md();
    write_atomic(&path, content.as_bytes())?;
    Ok(path)
}

pub fn dirty_communities(
    root: &Path,
    mem_dir: &Path,
    graph: &GraphData,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let ledger = read_ledger(mem_dir)?;
    let mut file_to_module: HashMap<String, LedgerEntry> = HashMap::new();
    for entry in &ledger {
        if entry.status == "active" {
            for cover in &entry.covers {
                file_to_module.insert(cover.clone(), entry.clone());
            }
        }
    }

    let mut dirty_result = Vec::new();
    let mut hash_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut mod_fresh: HashMap<String, Freshness> = HashMap::new();

    for (comm_name, files) in &graph.communities {
        let mut is_dirty = false;
        for file in files {
            if let Some(entry) = file_to_module.get(file) {
                let freshness = mod_fresh
                    .entry(entry.id.clone())
                    .or_insert_with(|| check_module_freshness_cached(root, mem_dir, entry, &mut hash_cache));
                if *freshness != Freshness::Fresh {
                    is_dirty = true;
                    break;
                }
            } else {
                is_dirty = true;
                break;
            }
        }

        if is_dirty {
            dirty_result.push((comm_name.clone(), files.clone()));
        }
    }

    Ok(dirty_result)
}

/// `strip` cuts text the CLI appended to a stored prompt, so only the user's own words are kept.
pub fn mine_sessions(
    root: &Path,
    mem_dir: &Path,
    sessions_dir: &Path,
    strip: impl Fn(&str) -> &str,
) -> Result<(usize, Option<LedgerEntry>), String> {
    let mark_path = mem_dir.join("sessions.mark");
    let mut watermarks: BTreeMap<String, String> = BTreeMap::new();
    if mark_path.exists() {
        if let Ok(content) = fs::read_to_string(&mark_path) {
            for line in content.lines() {
                let parts: Vec<&str> = line.split('\t').collect();
                if parts.len() >= 2 {
                    watermarks.insert(parts[0].to_string(), parts[1].to_string());
                }
            }
        }
    }

    if !sessions_dir.exists() {
        return Ok((0, None));
    }

    let mut mined_lines = Vec::new();
    let mut new_watermarks = watermarks.clone();

    let paths = match fs::read_dir(sessions_dir) {
        Ok(p) => p,
        Err(_) => return Ok((0, None)),
    };

    let mut session_files = Vec::new();
    for entry in paths {
        if let Ok(entry) = entry {
            let path = entry.path();
            if path.is_file() {
                if let Some(ext) = path.extension() {
                    if ext == "jsonl" {
                        session_files.push(path);
                    }
                }
            }
        }
    }

    session_files.sort();

    let mut total_new = 0;

    for sess_path in session_files {
        let file_stem = match sess_path.file_stem().and_then(|s| s.to_str()) {
            Some(s) => s.to_string(),
            None => continue,
        };

        let content = match fs::read_to_string(&sess_path) {
            Ok(c) => c,
            Err(_) => continue,
        };

        let mut session_cwd: Option<String> = None;
        let mut entry_counter = 0;
        let mut parsed_entries = Vec::new();

        for line_str in content.lines() {
            let line_str = line_str.trim();
            if line_str.is_empty() {
                continue;
            }
            entry_counter += 1;
            if let Ok(pjson::Value::Obj(map)) = pjson::parse(line_str) {
                let entry_id = map
                    .get("id")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| format!("e{}", entry_counter));
                let type_val = map.get("type").and_then(|v| v.as_str()).unwrap_or("");
                if type_val == "meta" {
                    if let Some(cwd_val) = map.get("cwd").and_then(|v| v.as_str()) {
                        session_cwd = Some(cwd_val.to_string());
                    }
                }
                parsed_entries.push((entry_id, type_val.to_string(), map));
            }
        }

        if let Some(ref cwd) = session_cwd {
            let cwd_path = Path::new(cwd);
            if !path_is_under(cwd_path, root) {
                continue;
            }
        } else {
            continue;
        }

        let last_watermark = watermarks.get(&file_stem).cloned();
        let mut past_watermark = last_watermark.is_none();
        let mut latest_entry_id = last_watermark.clone().unwrap_or_default();

        for (entry_id, type_val, map) in parsed_entries {
            if let Some(ref lw) = last_watermark {
                if !past_watermark {
                    if &entry_id == lw {
                        past_watermark = true;
                    }
                    continue;
                }
            }

            if type_val == "user" || type_val == "assistant" {
                let text = map.get("text")
                    .and_then(|v| v.as_str())
                    .or_else(|| map.get("content").and_then(|v| v.as_str()))
                    .unwrap_or("");

                let snippet: String = strip(text).chars().take(160).collect();
                let snippet = snippet.replace('\n', " ");

                mined_lines.push(format!("- [{}@{}] ({}): {}", file_stem, entry_id, type_val, snippet));
                total_new += 1;
                latest_entry_id = entry_id;
            }
        }

        if !latest_entry_id.is_empty() {
            new_watermarks.insert(file_stem, latest_entry_id);
        }
    }

    if total_new == 0 {
        return Ok((0, None));
    }

    let modules_dir = mem_dir.join("modules");
    let sessions_pmd_path = modules_dir.join("sessions.pmd");
    let mut existing_lines = Vec::new();

    if sessions_pmd_path.exists() {
        if let Ok(raw) = fs::read_to_string(&sessions_pmd_path) {
            if let Ok(parsed) = crate::store::parse_pmd(&raw) {
                for sec in parsed.sections {
                    for l in sec.body.lines() {
                        let l = l.trim();
                        if !l.is_empty() {
                            existing_lines.push(l.to_string());
                        }
                    }
                }
            }
        }
    }

    for ml in mined_lines {
        if !existing_lines.contains(&ml) {
            existing_lines.push(ml);
        }
    }

    let body_content = existing_lines.join("\n");

    let raw_pmd = format!(
        "---\nid: sessions\ntopic: Mined session activity and prompt history\norigin: cli\ncovers: []\n---\n\n## Session History\n{}\n",
        body_content
    );

    let req = WriteModuleReq {
        id: "sessions".to_string(),
        topic: "Mined session activity and prompt history".to_string(),
        covers: vec![],
        origin: "cli".to_string(),
        raw_pmd,
        budget_cap: 16000,
    };

    let entry = write_module(root, mem_dir, Some(sessions_dir), &[], req)?;

    let mut mark_content = String::new();
    for (k, v) in &new_watermarks {
        mark_content.push_str(&format!("{}\t{}\n", k, v));
    }
    write_atomic(&mark_path, mark_content.as_bytes())?;

    Ok((total_new, Some(entry)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_upsert_agents_md_idempotency() {
        let scratch = &tools::test_scratch_dir("pmem_build_idempotency");
        let _ = fs::remove_dir_all(scratch);
        fs::create_dir_all(scratch).unwrap();

        let changed1 = upsert_agents_md(scratch).unwrap();
        assert!(changed1);

        let content1 = fs::read_to_string(scratch.join("AGENTS.md")).unwrap();
        assert!(content1.contains("<!-- pmem:start -->"));

        let changed2 = upsert_agents_md(scratch).unwrap();
        assert!(!changed2);

        let content2 = fs::read_to_string(scratch.join("AGENTS.md")).unwrap();
        assert_eq!(content1, content2);

        let _ = fs::remove_dir_all(scratch);
    }

    #[test]
    fn test_mine_sessions_filtering_and_watermark() {
        fn strip(t: &str) -> &str {
            t.split("[hint]").next().unwrap_or("")
        }
        let scratch = &tools::test_scratch_dir("pmem_build_mine");
        let _ = fs::remove_dir_all(scratch);
        fs::create_dir_all(scratch).unwrap();

        let root = scratch.join("root");
        let mem_dir = scratch.join("mem");
        let sessions_dir = scratch.join("sessions");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&mem_dir).unwrap();
        fs::create_dir_all(&sessions_dir).unwrap();

        let root_str = root.to_string_lossy().replace('\\', "\\\\");
        let other_root = r"E:\\OtherProject";

        let sess1_path = sessions_dir.join("sess1.jsonl");
        let sess1_content = format!(
            "{{\"type\":\"meta\",\"cwd\":\"{}\"}}\n{{\"type\":\"user\",\"text\":\"Hello Peridot[hint]not the user\"}}\n{{\"type\":\"assistant\",\"text\":\"Hi there!\"}}\n",
            root_str
        );
        fs::write(&sess1_path, sess1_content).unwrap();

        let sess2_path = sessions_dir.join("sess2.jsonl");
        let sess2_content = format!(
            "{{\"type\":\"meta\",\"cwd\":\"{}\"}}\n{{\"type\":\"user\",\"text\":\"Other project prompt\"}}\n",
            other_root
        );
        fs::write(&sess2_path, sess2_content).unwrap();

        let (count1, entry1) = mine_sessions(&root, &mem_dir, &sessions_dir, strip).unwrap();
        assert_eq!(count1, 2);
        assert!(entry1.is_some());

        let pmd_path = mem_dir.join("modules").join("sessions.pmd");
        let pmd_content = fs::read_to_string(&pmd_path).unwrap();
        assert!(pmd_content.contains("Hello Peridot"));
        assert!(!pmd_content.contains("not the user"));
        assert!(!pmd_content.contains("Other project prompt"));

        let (count2, entry2) = mine_sessions(&root, &mem_dir, &sessions_dir, strip).unwrap();
        assert_eq!(count2, 0);
        assert!(entry2.is_none());

        let mut f = fs::OpenOptions::new().append(true).open(&sess1_path).unwrap();
        use std::io::Write;
        writeln!(f, "{{\"type\":\"user\",\"text\":\"Second prompt\"}}").unwrap();

        let (count3, entry3) = mine_sessions(&root, &mem_dir, &sessions_dir, strip).unwrap();
        assert_eq!(count3, 1);
        assert!(entry3.is_some());

        let pmd_content_updated = fs::read_to_string(&pmd_path).unwrap();
        assert!(pmd_content_updated.contains("Second prompt"));

        let _ = fs::remove_dir_all(scratch);
    }
}
