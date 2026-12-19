// Engineered by uncoalesced
use std::fs;
use std::path::Path;
use crate::store::{
    append_history, now_secs, parse_pmd, read_ledger, valid_id, write_atomic, write_deps, HistoryEvent, LedgerEntry,
};

pub struct WriteModuleReq {
    pub id: String,
    pub topic: String,
    pub covers: Vec<String>,
    pub origin: String,
    pub raw_pmd: String,
    pub budget_cap: usize,
}

pub fn extract_file_line_pointers(text: &str) -> Vec<(String, usize)> {
    let mut pointers = Vec::new();
    let code_exts = [".rs", ".py", ".ts", ".js", ".go", ".c", ".h", ".cpp", ".md", ".toml", ".json"];

    for word in text.split(|c: char| c.is_whitespace() || c == '`' || c == '"' || c == '\'' || c == '(' || c == ')') {
        if let Some(colon_idx) = word.rfind(':') {
            let path_part = &word[..colon_idx];
            let line_part = &word[colon_idx + 1..];
            if let Ok(line_num) = line_part.parse::<usize>() {
                let has_slash = path_part.contains('/') || path_part.contains('\\');
                let has_valid_ext = code_exts.iter().any(|ext| path_part.ends_with(ext));
                let is_secret = tools::is_secret_file(Path::new(path_part));
                if has_slash || has_valid_ext || is_secret {
                    pointers.push((path_part.to_string(), line_num));
                }
            }
        }
    }
    pointers
}

pub fn extract_session_pointers(text: &str) -> Vec<(String, String)> {
    let mut pointers = Vec::new();
    // Pattern: <hex-id>@e<digits> e.g. 6789abcd-1234@e17
    for word in text.split(|c: char| c.is_whitespace() || c == '`' || c == '"' || c == '\'' || c == '(' || c == ')') {
        if let Some(at_idx) = word.find("@e") {
            let session_id = &word[..at_idx];
            let epoch_part = &word[at_idx + 2..];
            if !session_id.is_empty() && !epoch_part.is_empty() && epoch_part.chars().all(|c| c.is_ascii_digit()) {
                pointers.push((session_id.to_string(), word.to_string()));
            }
        }
    }
    pointers
}

fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c) || c == '-')
}

pub fn write_module(
    root: &Path,
    mem_dir: &Path,
    sessions_dir: Option<&Path>,
    indexed_symbols: &[String],
    req: WriteModuleReq,
) -> Result<LedgerEntry, String> {
    // 1. Validate id
    if !valid_id(&req.id) {
        return Err(format!("Invalid module id: {}", req.id));
    }

    // 2. Refuse if any covers path triggers tools::is_secret_file
    for cover in &req.covers {
        if tools::is_secret_file(Path::new(cover)) {
            return Err(format!("Refusing to cover secret file: {}", cover));
        }
    }

    // 3. Parse .pmd
    let pmd = parse_pmd(&req.raw_pmd)?;

    // 4. Check budget cap
    if req.budget_cap > 0 {
        let tokens = crate::hash::estimate_tokens(&req.raw_pmd);
        if tokens > req.budget_cap {
            return Err(format!("Budget cap exceeded: estimated tokens {} > cap {}", tokens, req.budget_cap));
        }
    }

    // 5. Verify every file:line pointer in section bodies resolves inside root and is not secret
    let mut all_body_text = String::new();
    for sec in &pmd.sections {
        all_body_text.push_str(&sec.body);
        all_body_text.push('\n');
    }

    let canon_root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let file_pointers = extract_file_line_pointers(&all_body_text);
    for (path_str, line_num) in file_pointers {
        let full_path = root.join(&path_str);
        let canon_full = fs::canonicalize(&full_path).map_err(|_| {
            format!("Self-test failed: referenced file does not exist: {}", path_str)
        })?;
        if !crate::root::path_is_under(&canon_full, &canon_root) {
            return Err(format!("Self-test failed: path escapes workspace root: {}", path_str));
        }
        if tools::is_secret_file(&canon_full) {
            return Err(format!("Self-test failed: refusing to reference secret file: {}", path_str));
        }
        if let Ok(content) = fs::read_to_string(&canon_full) {
            let total_lines = content.lines().count();
            if line_num == 0 || line_num > total_lines {
                return Err(format!("Self-test failed: line {} out of range (1..={}) in file {}", line_num, total_lines, path_str));
            }
        } else {
            return Err(format!("Self-test failed: could not read file {}", path_str));
        }
    }

    // 6. Verify sessions and exact entry IDs if applicable
    let session_pointers = extract_session_pointers(&all_body_text);
    if req.id == "sessions" || (!session_pointers.is_empty()) {
        if let Some(sdir) = sessions_dir {
            for (sess_id, full_ref) in session_pointers {
                if !valid_session_id(&sess_id) {
                    return Err(format!("Self-test failed: invalid session ID '{}'", sess_id));
                }
                let sess_file = sdir.join(format!("{}.jsonl", sess_id));
                if !sess_file.exists() {
                    return Err(format!("Self-test failed: referenced session log does not exist for session ID {}", sess_id));
                }
                let entry_id = full_ref
                    .split_once('@')
                    .map(|(_, e)| e)
                    .unwrap_or("");
                let content = fs::read_to_string(&sess_file)
                    .map_err(|e| format!("Self-test failed: could not read session {}: {}", sess_id, e))?;
                let found_entry = content.lines().filter(|l| !l.trim().is_empty()).any(|line| {
                    pjson::parse(line)
                        .ok()
                        .and_then(|v| v.get("id").and_then(|x| x.as_str()).map(|s| s == entry_id))
                        .unwrap_or(false)
                });
                if !found_entry {
                    return Err(format!("Self-test failed: session {} has no entry '{}'", sess_id, entry_id));
                }
            }
        } else if !session_pointers.is_empty() {
            return Err("Self-test failed: session pointers found but sessions_dir not provided".to_string());
        }
    }

    // 7. Symbol coverage check (20% floor)
    if !indexed_symbols.is_empty() && req.id != "sessions" {
        let min_required = std::cmp::min(indexed_symbols.len(), std::cmp::max(1, indexed_symbols.len() / 5));
        let mut matched_count = 0;
        let lower_body = all_body_text.to_lowercase();
        for sym in indexed_symbols {
            if lower_body.contains(&sym.to_lowercase()) {
                matched_count += 1;
            }
        }
        if matched_count < min_required {
            return Err(format!(
                "Self-test failed: symbol coverage too low. Matched {} symbols, required at least {} (20% floor of {})",
                matched_count, min_required, indexed_symbols.len()
            ));
        }
    }

    // 8. Archive existing module if present
    let modules_dir = mem_dir.join("modules");
    let existing_pmd_path = modules_dir.join(format!("{}.pmd", req.id));
    if existing_pmd_path.exists() {
        let history_dir = modules_dir.join(format!("{}.history", req.id));
        let ts = now_secs();
        let history_file = history_dir.join(format!("{}.pmd", ts));
        if let Ok(bytes) = fs::read(&existing_pmd_path) {
            let _ = write_atomic(&history_file, &bytes);
        }
    }

    // 9. Hash covered files into .deps
    let mut deps_list = Vec::new();
    for cover in &req.covers {
        let full_path = root.join(cover);
        let sha = if full_path.exists() {
            crate::hash::sha256_file(&full_path).unwrap_or_default()
        } else {
            String::new()
        };
        deps_list.push((cover.clone(), sha));
    }
    write_deps(mem_dir, &req.id, &deps_list)?;

    // 10. Write .pmd
    let pmd_path = modules_dir.join(format!("{}.pmd", req.id));
    let pmd_bytes = req.raw_pmd.as_bytes();
    write_atomic(&pmd_path, pmd_bytes)?;
    let content_sha256 = crate::hash::sha256_hex(pmd_bytes);

    // 11. Upsert ledger
    let ts = now_secs();
    let commit = crate::git::head_short(root);
    let prev_status = read_ledger(mem_dir)
        .ok()
        .and_then(|list| list.into_iter().find(|e| e.id == req.id).map(|e| e.status));
    let entry = LedgerEntry {
        id: req.id.clone(),
        topic: req.topic.clone(),
        covers: req.covers.clone(),
        origin: req.origin.clone(),
        status: "active".to_string(),
        updated_at: ts,
        content_sha256,
        verified_commit: commit.clone(),
    };
    LedgerEntry::upsert_ledger(mem_dir, entry.clone())?;
    let _ = append_history(
        mem_dir,
        &HistoryEvent {
            ts,
            target_id: entry.id.clone(),
            action: if prev_status.is_some() { "update_module" } else { "write_module" }.into(),
            origin: entry.origin.clone(),
            commit,
            prev_status,
            new_status: Some("active".into()),
            reason: entry.topic.clone(),
        },
    );

    Ok(entry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{check_module_freshness, Freshness, Fact, append_fact};

    #[test]
    fn test_write_module_and_freshness() {
        let scratch = &tools::test_scratch_dir("pmem_write_test");
        let _ = fs::remove_dir_all(scratch);
        fs::create_dir_all(scratch).unwrap();

        let root = scratch.join("root");
        let mem_dir = scratch.join("mem");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&mem_dir).unwrap();

        // Create a target source file
        let src_file = root.join("src/main.rs");
        fs::create_dir_all(src_file.parent().unwrap()).unwrap();
        fs::write(&src_file, "fn main() {\n    println!(\"hello\");\n}\n").unwrap();

        let raw_pmd = format!(
            "---\nid: my_mod\ntopic: Main module\norigin: test\ncovers: [\"src/main.rs\"]\n---\n\n## Section 1\nSee src/main.rs:2 for details.\n"
        );

        let req = WriteModuleReq {
            id: "my_mod".to_string(),
            topic: "Main module".to_string(),
            covers: vec!["src/main.rs".to_string()],
            origin: "test".to_string(),
            raw_pmd,
            budget_cap: 1000,
        };

        let symbols = vec!["main".to_string()];
        let entry = write_module(&root, &mem_dir, None, &symbols, req).unwrap();
        assert_eq!(entry.id, "my_mod");

        // Check freshness (should be Fresh)
        let freshness = check_module_freshness(&root, &mem_dir, &entry);
        assert_eq!(freshness, Freshness::Fresh);

        // Modify source file -> should be Stale(1)
        fs::write(&src_file, "fn main() {\n    println!(\"changed\");\n}\n").unwrap();
        let freshness = check_module_freshness(&root, &mem_dir, &entry);
        assert_eq!(freshness, Freshness::Stale(1));

        // Delete source file -> should be Missing(1)
        fs::remove_file(&src_file).unwrap();
        let freshness = check_module_freshness(&root, &mem_dir, &entry);
        assert_eq!(freshness, Freshness::Missing(1));

        let _ = fs::remove_dir_all(scratch);
    }

    #[test]
    fn test_facts() {
        let scratch = &tools::test_scratch_dir("pmem_facts_test");
        let _ = fs::remove_dir_all(scratch);
        fs::create_dir_all(scratch).unwrap();

        let root = scratch.join("root");
        let mem_dir = scratch.join("mem");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&mem_dir).unwrap();

        let fact = Fact {
            id: "".to_string(),
            kind: "architecture".to_string(),
            title: "Test fact".to_string(),
            body: "Some fact body".to_string(),
            rationale: "Because".to_string(),
            anchors: vec![],
            tags: vec!["test".to_string()],
            origin: "test".to_string(),
            status: "".to_string(),
            created_at: 0,
            supersedes: None,
            certainty: "verified".to_string(),
            verified_commit: None,
        };

        let appended = append_fact(&mem_dir, fact, &root).unwrap();
        assert_eq!(appended.id, "F001");
        assert_eq!(appended.status, "active");

        let facts = crate::store::read_facts(&mem_dir).unwrap();
        assert_eq!(facts.len(), 1);

        let _ = fs::remove_dir_all(scratch);
    }

    #[test]
    fn test_write_module_rejects_traversal_secrets_and_bad_session_entry() {
        let scratch = &tools::test_scratch_dir("pmem_write_sec_test");
        let _ = fs::remove_dir_all(scratch);
        let root = scratch.join("root");
        let mem_dir = scratch.join("mem");
        let sess_dir = scratch.join("sessions");
        fs::create_dir_all(&root).unwrap();
        fs::create_dir_all(&mem_dir).unwrap();
        fs::create_dir_all(&sess_dir).unwrap();

        fs::write(scratch.join("outside.rs"), "fn outside() {}\n").unwrap();
        fs::write(root.join(".env"), "SECRET=abc\n").unwrap();
        fs::write(sess_dir.join("abc123.jsonl"), "{\"id\":\"e1\",\"type\":\"meta\"}\n").unwrap();

        // 1. Traversal outside root
        let err = write_module(
            &root,
            &mem_dir,
            None,
            &[],
            WriteModuleReq {
                id: "m1".into(),
                topic: "t".into(),
                covers: vec![],
                origin: "test".into(),
                raw_pmd: "---\nid: m1\ntopic: t\norigin: test\ncovers: []\n---\n\n## S\nSee ../outside.rs:1\n".into(),
                budget_cap: 1000,
            },
        )
        .unwrap_err();
        assert!(err.contains("escapes workspace root"), "got: {err}");

        // 2. Secret file pointer
        let err = write_module(
            &root,
            &mem_dir,
            None,
            &[],
            WriteModuleReq {
                id: "m2".into(),
                topic: "t".into(),
                covers: vec![],
                origin: "test".into(),
                raw_pmd: "---\nid: m2\ntopic: t\norigin: test\ncovers: []\n---\n\n## S\nSee .env:1\n".into(),
                budget_cap: 1000,
            },
        )
        .unwrap_err();
        assert!(err.contains("secret file"), "got: {err}");

        // 3. Bad session entry ID
        let err = write_module(
            &root,
            &mem_dir,
            Some(&sess_dir),
            &[],
            WriteModuleReq {
                id: "m3".into(),
                topic: "t".into(),
                covers: vec![],
                origin: "test".into(),
                raw_pmd: "---\nid: m3\ntopic: t\norigin: test\ncovers: []\n---\n\n## S\nSee abc123@e99999\n".into(),
                budget_cap: 1000,
            },
        )
        .unwrap_err();
        assert!(err.contains("no entry 'e99999'"), "got: {err}");

        // 4. Session ID traversal attempt
        let err = write_module(
            &root,
            &mem_dir,
            Some(&sess_dir),
            &[],
            WriteModuleReq {
                id: "m4".into(),
                topic: "t".into(),
                covers: vec![],
                origin: "test".into(),
                raw_pmd: "---\nid: m4\ntopic: t\norigin: test\ncovers: []\n---\n\n## S\nSee ../../secret@e1\n".into(),
                budget_cap: 1000,
            },
        )
        .unwrap_err();
        assert!(err.contains("invalid session ID"), "got: {err}");

        let _ = fs::remove_dir_all(scratch);
    }
}
