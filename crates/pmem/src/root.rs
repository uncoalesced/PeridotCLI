// Engineered by uncoalesced

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn find_project_root(start: &Path) -> PathBuf {
    let canon = fs::canonicalize(start).unwrap_or_else(|_| start.to_path_buf());
    
    // Walk ancestors looking first for any ancestor containing .peridot (directory)
    let mut current = Some(canon.as_path());
    while let Some(path) = current {
        let peridot_path = path.join(".peridot");
        if peridot_path.is_dir() {
            return path.to_path_buf();
        }
        current = path.parent();
    }

    // Else walk ancestors looking for any ancestor containing .git (file or dir)
    let mut current = Some(canon.as_path());
    while let Some(path) = current {
        let git_path = path.join(".git");
        if git_path.exists() {
            return path.to_path_buf();
        }
        current = path.parent();
    }

    // Else return canonicalized start
    canon
}

pub fn project_id(root: &Path) -> String {
    let canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let shown = tools::show(&canon);
    let normalized = if cfg!(windows) {
        shown.to_lowercase()
    } else {
        shown
    };
    let hash = crate::hash::sha256_hex(normalized.as_bytes());
    hash.chars().take(16).collect()
}

pub fn memory_dir(root: &Path) -> PathBuf {
    root.join(".peridot").join("memory")
}

const ENSURE_GITIGNORE_SH: &str = "\
#!/usr/bin/env sh
# Append .peridot/ to the end of ../.gitignore once on first setup.
set -eu
PERIDOT_DIR=$(CDPATH= cd -- \"$(dirname -- \"$0\")\" && pwd)
ROOT_DIR=$(dirname -- \"$PERIDOT_DIR\")
MARKER=\"$PERIDOT_DIR/.gitignore_done\"
[ -f \"$MARKER\" ] && exit 0
GITIGNORE=\"$ROOT_DIR/.gitignore\"
if [ -f \"$GITIGNORE\" ] && grep -qxE '[[:space:]]*\\.peridot(/|/\\*)?[[:space:]]*' \"$GITIGNORE\" 2>/dev/null; then
  :
else
  if [ -f \"$GITIGNORE\" ] && [ -s \"$GITIGNORE\" ]; then
    last_byte=$(tail -c 1 \"$GITIGNORE\" 2>/dev/null || true)
    [ -n \"$last_byte\" ] && printf '\\n' >> \"$GITIGNORE\"
  fi
  printf '.peridot/\\n' >> \"$GITIGNORE\"
fi
: > \"$MARKER\"
";

pub fn ensure_gitignore(root: &Path) -> Result<bool, String> {
    let peridot_dir = root.join(".peridot");
    let marker = peridot_dir.join(".gitignore_done");
    if marker.exists() {
        return Ok(false);
    }

    fs::create_dir_all(&peridot_dir).map_err(|e| e.to_string())?;
    let script_path = peridot_dir.join("ensure-gitignore.sh");
    if !script_path.exists() {
        crate::store::write_atomic(&script_path, ENSURE_GITIGNORE_SH.as_bytes())?;
    }

    let gitignore_path = root.join(".gitignore");
    let mut content = String::new();
    let mut exists = false;
    let mut already_ignored = false;

    if gitignore_path.exists() {
        exists = true;
        content = fs::read_to_string(&gitignore_path).map_err(|e| e.to_string())?;
        for line in content.lines() {
            let trimmed = line.trim();
            if matches!(trimmed, ".peridot" | ".peridot/" | ".peridot/*") {
                already_ignored = true;
                break;
            }
        }
    }

    let mut updated = false;
    if !already_ignored {
        let to_append = if !exists || content.ends_with('\n') || content.is_empty() {
            ".peridot/\n"
        } else {
            "\n.peridot/\n"
        };
        let new_content = format!("{content}{to_append}");
        crate::store::write_atomic(&gitignore_path, new_content.as_bytes())?;
        updated = true;
    }

    crate::store::write_atomic(&marker, b"1\n")?;
    Ok(updated)
}

pub fn register_project(data_dir: &Path, root: &Path) -> Result<String, String> {
    fs::create_dir_all(data_dir).map_err(|e| e.to_string())?;
    let projects_txt = data_dir.join("projects.txt");
    
    let canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let shown = tools::show(&canon);
    let norm_root = if cfg!(windows) { shown.to_lowercase() } else { shown };
    let id = project_id(root);
    
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();

    let mut lines = Vec::new();
    if projects_txt.exists() {
        let content = fs::read_to_string(&projects_txt).map_err(|e| e.to_string())?;
        for line in content.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let parts: Vec<&str> = line.split('\t').collect();
            if parts.len() >= 2 {
                let existing_id = parts[0];
                let existing_root = parts[1];
                let existing_norm = if cfg!(windows) { existing_root.to_lowercase() } else { existing_root.to_string() };
                
                if existing_id == id || existing_norm == norm_root {
                    // Skip old entry, we will update/replace it
                    continue;
                }
            }
            lines.push(line.to_string());
        }
    }

    let new_row = format!("{}\t{}\t{}", id, tools::show(&canon), now);
    lines.push(new_row);

    let new_content = lines.join("\n") + "\n";
    crate::store::write_atomic(&projects_txt, new_content.as_bytes())?;
    Ok(id)
}

pub fn path_is_under(child: &Path, root: &Path) -> bool {
    let Ok(canon_child) = tools::resolve_normalized(child) else {
        return false;
    };
    let Ok(canon_root) = tools::resolve_normalized(root) else {
        return false;
    };

    let s_child = tools::show(&canon_child);
    let s_root = tools::show(&canon_root);

    let n_child = if cfg!(windows) { s_child.to_lowercase() } else { s_child };
    let n_root = if cfg!(windows) { s_root.to_lowercase() } else { s_root };

    Path::new(&n_child).starts_with(Path::new(&n_root))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch_dir(name: &str) -> PathBuf {
        let base = tools::test_scratch_dir(&format!("pmem_root_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn test_path_is_under_blocks_nonexistent_parent_traversal() {
        let dir = scratch_dir("traversal");
        let root = dir.join("ws");
        fs::create_dir_all(&root).unwrap();
        assert!(path_is_under(&root.join("sub/new.json"), &root));
        assert!(!path_is_under(&root.join("../outside.json"), &root));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_peridot_wins_over_git() {
        let dir = scratch_dir("peridot_wins");
        let sub = dir.join("a").join("b");
        fs::create_dir_all(&sub).unwrap();
        
        // Put .git in parent, .peridot in dir
        fs::create_dir(dir.join(".git")).unwrap();
        fs::create_dir(dir.join(".peridot")).unwrap();

        let found = find_project_root(&sub);
        assert_eq!(fs::canonicalize(&found).unwrap(), fs::canonicalize(&dir).unwrap());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_git_wins_over_cwd() {
        let dir = scratch_dir("git_wins");
        let sub = dir.join("a").join("b");
        fs::create_dir_all(&sub).unwrap();

        fs::create_dir(dir.join(".git")).unwrap();

        let found = find_project_root(&sub);
        assert_eq!(fs::canonicalize(&found).unwrap(), fs::canonicalize(&dir).unwrap());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_project_id_deterministic() {
        let dir = scratch_dir("proj_id");
        let id1 = project_id(&dir);
        let id2 = project_id(&dir);
        assert_eq!(id1.len(), 16);
        assert_eq!(id1, id2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_ensure_gitignore_idempotent() {
        let dir = scratch_dir("gitignore");
        fs::write(dir.join(".gitignore"), "target/\nnode_modules/").unwrap();

        let changed1 = ensure_gitignore(&dir).unwrap();
        assert!(changed1);

        let content1 = fs::read_to_string(dir.join(".gitignore")).unwrap();
        assert_eq!(content1, "target/\nnode_modules/\n.peridot/\n");
        assert!(dir.join(".peridot").join(".gitignore_done").is_file());
        assert!(dir.join(".peridot").join("ensure-gitignore.sh").is_file());

        // Second run must be a no-op even if .gitignore is edited afterwards.
        fs::write(dir.join(".gitignore"), "target/\n").unwrap();
        let changed2 = ensure_gitignore(&dir).unwrap();
        assert!(!changed2);
        assert_eq!(fs::read_to_string(dir.join(".gitignore")).unwrap(), "target/\n");

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_register_project() {
        let dir = scratch_dir("register");
        let data_dir = dir.join("data");
        let proj_root = dir.join("my_proj");
        fs::create_dir_all(&proj_root).unwrap();

        let id = register_project(&data_dir, &proj_root).unwrap();
        assert_eq!(id.len(), 16);

        let projects_txt = data_dir.join("projects.txt");
        assert!(projects_txt.exists());

        let content = fs::read_to_string(&projects_txt).unwrap();
        assert!(content.contains(&id));

        // Update (call again)
        let id2 = register_project(&data_dir, &proj_root).unwrap();
        assert_eq!(id, id2);

        let content2 = fs::read_to_string(&projects_txt).unwrap();
        let lines: Vec<&str> = content2.lines().collect();
        // Should have only 1 line for this project
        let count = lines.iter().filter(|l| l.contains(&id)).count();
        assert_eq!(count, 1);

        let _ = fs::remove_dir_all(&dir);
    }
}
