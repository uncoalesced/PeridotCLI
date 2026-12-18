// Engineered by uncoalesced

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct GitInfo {
    pub head: Option<String>,
    pub dirty: Vec<String>,
    pub cochange: Vec<(String, String, f64)>,
}

/// Fast `git rev-parse --short HEAD` lookup without walking history.
pub fn head_short(root: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

pub fn collect_git_info(root: &Path, max_commits: usize) -> GitInfo {
    let mut info = GitInfo::default();

    // 1. rev-parse --short HEAD
    let head_output = Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("rev-parse")
        .arg("--short")
        .arg("HEAD")
        .output();

    if let Ok(out) = head_output {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                info.head = Some(s);
            }
        }
    }

    if info.head.is_none() {
        return info;
    }

    // 2. status --porcelain
    let status_output = Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("status")
        .arg("--porcelain")
        .output();

    if let Ok(out) = status_output {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                if line.len() > 3 {
                    let path = line[3..].trim().to_string();
                    if !path.is_empty() {
                        info.dirty.push(path);
                    }
                }
            }
        }
    }

    // 3. log --name-only --pretty=format:---COMMIT--- -n <max_commits>
    let log_output = Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("log")
        .arg("--name-only")
        .arg("--pretty=format:---COMMIT---")
        .arg("-n")
        .arg(&max_commits.to_string())
        .output();

    if let Ok(out) = log_output {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let commits = text.split("---COMMIT---");
            let mut pair_weights: HashMap<(String, String), f64> = HashMap::new();

            for (commit_idx, commit_block) in commits.enumerate() {
                let files: Vec<String> = commit_block
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();

                if files.len() < 2 || files.len() > 40 {
                    continue;
                }

                let decay = 0.98_f64.powi(commit_idx as i32);

                for i in 0..files.len() {
                    for j in (i + 1)..files.len() {
                        let mut pair = (files[i].clone(), files[j].clone());
                        if pair.0 > pair.1 {
                            pair = (pair.1, pair.0);
                        }
                        *pair_weights.entry(pair).or_insert(0.0) += decay;
                    }
                }
            }

            let mut cochange_vec: Vec<(String, String, f64)> = pair_weights
                .into_iter()
                .map(|((f1, f2), w)| (f1, f2, w))
                .collect();

            cochange_vec.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap_or(std::cmp::Ordering::Equal));
            cochange_vec.truncate(500);
            info.cochange = cochange_vec;
        }
    }

    info
}

pub fn live_git_status(root: &Path) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("status")
        .arg("--short")
        .output();

    match output {
        Ok(out) => {
            if out.status.success() {
                String::from_utf8_lossy(&out.stdout).to_string()
            } else {
                format!(
                    "Git status failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )
            }
        }
        Err(_) => "Not a git repository or git command not available.".to_string(),
    }
}

pub fn live_git_log(root: &Path, limit: usize) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("log")
        .arg("--oneline")
        .arg("-n")
        .arg(&limit.to_string())
        .output();

    match output {
        Ok(out) => {
            if out.status.success() {
                String::from_utf8_lossy(&out.stdout).to_string()
            } else {
                format!(
                    "Git log failed: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )
            }
        }
        Err(_) => "Not a git repository or git command not available.".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_collect_git_info_non_git() {
        let temp_dir = tools::test_scratch_dir("pmem_git_non_git");
        let _ = std::fs::create_dir_all(&temp_dir);
        let info = collect_git_info(&temp_dir, 10);
        assert_eq!(info.head, None);
        assert!(info.dirty.is_empty());
        assert!(info.cochange.is_empty());
    }
}
