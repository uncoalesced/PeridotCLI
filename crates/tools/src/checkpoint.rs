// Engineered by uncoalesced
//! Reversible file checkpoints stored under `<data_dir>/checkpoints/<checkpoint-id>/`.
//!
//! Layout:
//! - `manifest.jsonl`: one compact JSON object per file write/edit
//!   `{cp_id, turn, seq, tool, path, existed, blob, pre_sha256, post_sha256, secret_skipped, time}`
//! - `blobs/<pre_sha256>`: deduplicated content-addressed pre-image bytes
//! - `restored.txt`: checkpoint IDs that have been fully restored

use crate::sha256::sha256_file;
use crate::{is_secret_file, show, write_atomic};
use pjson::{obj, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    pub cp_id: String,
    pub turn: u64,
    pub seq: u64,
    pub tool: String,
    pub path: String,
    pub existed: bool,
    pub blob: Option<String>,
    pub pre_sha256: Option<String>,
    pub post_sha256: Option<String>,
    pub secret_skipped: bool,
    pub time: u64,
}

impl ManifestEntry {
    fn to_json(&self) -> Value {
        obj([
            ("cp_id", self.cp_id.as_str().into()),
            ("turn", Value::Int(self.turn as i64)),
            ("seq", Value::Int(self.seq as i64)),
            ("tool", self.tool.as_str().into()),
            ("path", self.path.as_str().into()),
            ("existed", Value::Bool(self.existed)),
            ("blob", self.blob.as_deref().map(Value::from).unwrap_or(Value::Null)),
            ("pre_sha256", self.pre_sha256.as_deref().map(Value::from).unwrap_or(Value::Null)),
            ("post_sha256", self.post_sha256.as_deref().map(Value::from).unwrap_or(Value::Null)),
            ("secret_skipped", Value::Bool(self.secret_skipped)),
            ("time", Value::Int(self.time as i64)),
        ])
    }

    fn from_json(v: &Value) -> Result<Self, String> {
        let str_req = |k: &str| -> Result<String, String> {
            v.get(k)
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("manifest entry missing string '{k}'"))
        };
        let str_opt = |k: &str| -> Option<String> {
            v.get(k).and_then(Value::as_str).map(str::to_string)
        };
        let u64_req = |k: &str| -> Result<u64, String> {
            v.get(k)
                .and_then(Value::as_int)
                .filter(|&n| n >= 0)
                .map(|n| n as u64)
                .ok_or_else(|| format!("manifest entry missing integer '{k}'"))
        };
        let bool_req = |k: &str| -> Result<bool, String> {
            match v.get(k) {
                Some(Value::Bool(b)) => Ok(*b),
                _ => Err(format!("manifest entry missing bool '{k}'")),
            }
        };
        Ok(Self {
            cp_id: str_req("cp_id")?,
            turn: u64_req("turn")?,
            seq: u64_req("seq")?,
            tool: str_req("tool")?,
            path: str_req("path")?,
            existed: bool_req("existed")?,
            blob: str_opt("blob"),
            pre_sha256: str_opt("pre_sha256"),
            post_sha256: str_opt("post_sha256"),
            secret_skipped: bool_req("secret_skipped")?,
            time: u64_req("time")?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointSummary {
    pub cp_id: String,
    pub turn: u64,
    pub time: u64,
    pub files: Vec<String>,
    pub entry_count: usize,
    pub secret_skipped_count: usize,
    pub restored: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreAction {
    Restored,
    RemovedNewFile,
    AlreadyAbsent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredFile {
    pub path: String,
    pub action: RestoreAction,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreConflict {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreReport {
    pub cp_id: String,
    pub restored: Vec<RestoredFile>,
    pub conflicts: Vec<RestoreConflict>,
    pub secret_skipped: Vec<String>,
    pub steps_unwound: usize,
}

#[derive(Debug)]
pub struct PreImage {
    path: PathBuf,
    existed: bool,
    secret_skipped: bool,
    pre_bytes: Option<Vec<u8>>,
    pre_sha256: Option<String>,
}

#[derive(Debug, Default)]
struct StoreState {
    initialized: bool,
    current_turn: u64,
    active_cp_id: Option<String>,
    next_turn: u64,
    next_seq: u64,
}

pub struct CheckpointStore {
    dir: PathBuf,
    state: RefCell<StoreState>,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn path_key(p: &str) -> String {
    let norm = p.replace('\\', "/");
    if cfg!(windows) {
        norm.to_ascii_lowercase()
    } else {
        norm
    }
}

fn paths_match(entry_path: &str, filter: &Path) -> bool {
    let filter_str = show(filter);
    path_key(entry_path) == path_key(&filter_str)
}

impl CheckpointStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            state: RefCell::new(StoreState::default()),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.jsonl")
    }

    pub fn blobs_dir(&self) -> PathBuf {
        self.dir.join("blobs")
    }

    fn restored_marker_path(&self) -> PathBuf {
        self.dir.join("restored.txt")
    }

    /// Start a fresh turn boundary so the next recorded edit gets a new `cp_id`.
    pub fn begin_turn(&self) {
        let mut st = self.state.borrow_mut();
        st.active_cp_id = None;
    }

    /// End the current turn boundary.
    pub fn end_turn(&self) {
        let mut st = self.state.borrow_mut();
        st.active_cp_id = None;
    }

    pub fn current_cp_id(&self) -> Option<String> {
        self.state.borrow().active_cp_id.clone()
    }

    fn ensure_initialized(&self, st: &mut StoreState) -> Result<(), String> {
        if st.initialized {
            return Ok(());
        }
        let entries = self.entries()?;
        let max_turn = entries.iter().map(|e| e.turn).max().unwrap_or(0);
        let max_seq = entries.iter().map(|e| e.seq).max().unwrap_or(0);
        st.next_turn = max_turn + 1;
        st.next_seq = max_seq + 1;
        st.initialized = true;
        Ok(())
    }

    /// Capture pre-image state in memory before modifying `path`.
    /// Call ONLY after permission checks (and edit match checks) succeed.
    pub fn capture_pre(&self, path: &Path, protect_secrets: bool) -> Result<PreImage, String> {
        let existed = fs::symlink_metadata(path).is_ok();
        if protect_secrets && is_secret_file(path) {
            return Ok(PreImage {
                path: path.to_path_buf(),
                existed,
                secret_skipped: true,
                pre_bytes: None,
                pre_sha256: None,
            });
        }
        if !existed {
            return Ok(PreImage {
                path: path.to_path_buf(),
                existed: false,
                secret_skipped: false,
                pre_bytes: None,
                pre_sha256: None,
            });
        }
        let bytes = fs::read(path).map_err(|e| format!("{}: {e}", show(path)))?;
        let pre_sha = crate::sha256::sha256_hex(&bytes);
        Ok(PreImage {
            path: path.to_path_buf(),
            existed: true,
            secret_skipped: false,
            pre_bytes: Some(bytes),
            pre_sha256: Some(pre_sha),
        })
    }

    /// Persist pre-image blob (if applicable) and append a manifest line after a write/edit succeeds.
    pub fn record_post(&self, pre: PreImage, tool: &str, post_bytes: &[u8]) -> Result<ManifestEntry, String> {
        fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", show(&self.dir)))?;

        let (blob, pre_sha256, post_sha256) = if pre.secret_skipped {
            (None, None, None)
        } else {
            let post_sha = crate::sha256::sha256_hex(post_bytes);
            if let (Some(pre_sha), Some(bytes)) = (&pre.pre_sha256, &pre.pre_bytes) {
                let blobs = self.blobs_dir();
                fs::create_dir_all(&blobs).map_err(|e| format!("{}: {e}", show(&blobs)))?;
                let blob_path = blobs.join(pre_sha);
                if !blob_path.exists() {
                    write_atomic(&blob_path, bytes)?;
                }
                (Some(pre_sha.clone()), Some(pre_sha.clone()), Some(post_sha))
            } else {
                (None, None, Some(post_sha))
            }
        };

        let mut st = self.state.borrow_mut();
        self.ensure_initialized(&mut st)?;
        let cp_id = match &st.active_cp_id {
            Some(id) => id.clone(),
            None => {
                let turn = st.next_turn;
                st.next_turn += 1;
                st.current_turn = turn;
                let id = format!("cp-{turn:04}");
                st.active_cp_id = Some(id.clone());
                id
            }
        };
        let turn = st.current_turn.max(1);
        let seq = st.next_seq;
        st.next_seq += 1;

        let entry = ManifestEntry {
            cp_id,
            turn,
            seq,
            tool: tool.to_string(),
            path: show(&pre.path),
            existed: pre.existed,
            blob,
            pre_sha256,
            post_sha256,
            secret_skipped: pre.secret_skipped,
            time: now_secs(),
        };

        let manifest = self.manifest_path();
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&manifest)
            .map_err(|e| format!("{}: {e}", show(&manifest)))?;
        writeln!(f, "{}", pjson::dumps(&entry.to_json()))
            .map_err(|e| format!("{}: {e}", show(&manifest)))?;
        Ok(entry)
    }

    pub fn entries(&self) -> Result<Vec<ManifestEntry>, String> {
        let manifest = self.manifest_path();
        if !manifest.exists() {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(&manifest).map_err(|e| format!("{}: {e}", show(&manifest)))?;
        let mut out = Vec::new();
        for (i, line) in text.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let val = pjson::parse(trimmed)
                .map_err(|e| format!("{} line {}: {e}", show(&manifest), i + 1))?;
            out.push(ManifestEntry::from_json(&val)?);
        }
        Ok(out)
    }

    fn restored_set(&self) -> HashSet<String> {
        let p = self.restored_marker_path();
        let Ok(text) = fs::read_to_string(p) else {
            return HashSet::new();
        };
        text.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn mark_restored(&self, cp_id: &str) -> Result<(), String> {
        let existing = self.restored_set();
        if existing.contains(cp_id) {
            return Ok(());
        }
        fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", show(&self.dir)))?;
        let p = self.restored_marker_path();
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)
            .map_err(|e| format!("{}: {e}", show(&p)))?;
        writeln!(f, "{cp_id}").map_err(|e| format!("{}: {e}", show(&p)))
    }

    pub fn list(&self) -> Result<Vec<CheckpointSummary>, String> {
        let entries = self.entries()?;
        let restored = self.restored_set();
        let mut ordered_ids: Vec<String> = Vec::new();
        let mut groups: BTreeMap<String, Vec<ManifestEntry>> = BTreeMap::new();
        for e in entries {
            if !groups.contains_key(&e.cp_id) {
                ordered_ids.push(e.cp_id.clone());
            }
            groups.entry(e.cp_id.clone()).or_default().push(e);
        }
        let mut summaries = Vec::with_capacity(ordered_ids.len());
        for cp_id in ordered_ids {
            let group = &groups[&cp_id];
            let turn = group.first().map(|e| e.turn).unwrap_or(0);
            let time = group.iter().map(|e| e.time).max().unwrap_or(0);
            let mut seen_files = HashSet::new();
            let mut files = Vec::new();
            let mut secret_skipped_count = 0;
            for e in group {
                if e.secret_skipped {
                    secret_skipped_count += 1;
                }
                let key = path_key(&e.path);
                if seen_files.insert(key) {
                    files.push(e.path.clone());
                }
            }
            summaries.push(CheckpointSummary {
                restored: restored.contains(&cp_id),
                cp_id,
                turn,
                time,
                files,
                entry_count: group.len(),
                secret_skipped_count,
            });
        }
        Ok(summaries)
    }

    pub fn diff(&self, cp_id: Option<&str>) -> Result<String, String> {
        let entries = self.entries()?;
        if entries.is_empty() {
            return Ok("no checkpoints recorded".into());
        }
        let restored = self.restored_set();
        let target_id = match cp_id {
            Some(id) if !id.eq_ignore_ascii_case("last") => {
                if !entries.iter().any(|e| e.cp_id == id) {
                    return Err(format!("checkpoint '{id}' not found"));
                }
                id.to_string()
            }
            _ => entries
                .iter()
                .rev()
                .find(|e| !restored.contains(&e.cp_id))
                .or_else(|| entries.last())
                .map(|e| e.cp_id.clone())
                .ok_or_else(|| "no checkpoints recorded".to_string())?,
        };

        let mut cp_entries: Vec<&ManifestEntry> =
            entries.iter().filter(|e| e.cp_id == target_id).collect();
        cp_entries.sort_by_key(|e| e.seq);

        let mut file_order: Vec<String> = Vec::new();
        let mut by_file: BTreeMap<String, Vec<&ManifestEntry>> = BTreeMap::new();
        for e in cp_entries {
            let k = path_key(&e.path);
            if !by_file.contains_key(&k) {
                file_order.push(k.clone());
            }
            by_file.entry(k).or_default().push(e);
        }

        let mut sections = Vec::new();
        for key in file_order {
            let group = &by_file[&key];
            let first = group[0];
            let display_path = &first.path;
            if group.iter().any(|e| e.secret_skipped) {
                sections.push(format!(
                    "--- {display_path}\n+++ {display_path}\n(secret_skipped: diff withheld)"
                ));
                continue;
            }
            let pre_bytes = if first.existed {
                let blob_name = first
                    .blob
                    .as_deref()
                    .ok_or_else(|| format!("missing blob for {display_path}"))?;
                let blob_path = self
                    .blobs_dir()
                    .join(blob_name.strip_prefix("blobs/").unwrap_or(blob_name));
                Some(
                    fs::read(&blob_path)
                        .map_err(|e| format!("{}: {e}", show(&blob_path)))?,
                )
            } else {
                None
            };
            let cur_path = Path::new(display_path);
            let cur_bytes = if fs::symlink_metadata(cur_path).is_ok() {
                Some(fs::read(cur_path).map_err(|e| format!("{}: {e}", show(cur_path)))?)
            } else {
                None
            };
            sections.push(format_file_diff(&target_id, display_path, pre_bytes.as_deref(), cur_bytes.as_deref()));
        }

        Ok(sections.join("\n\n"))
    }

    pub fn restore(
        &self,
        target: &str,
        path_filter: Option<&Path>,
        force: bool,
    ) -> Result<RestoreReport, String> {
        let entries = self.entries()?;
        if entries.is_empty() {
            return Err("no checkpoints recorded".into());
        }
        let restored = self.restored_set();

        let target_id = if target.eq_ignore_ascii_case("last") {
            entries
                .iter()
                .rev()
                .find(|e| !restored.contains(&e.cp_id))
                .map(|e| e.cp_id.clone())
                .ok_or_else(|| "no unrestored checkpoints remaining".to_string())?
        } else {
            if !entries.iter().any(|e| e.cp_id == target) {
                return Err(format!("checkpoint '{target}' not found"));
            }
            if restored.contains(target) && !force && path_filter.is_none() {
                return Err(format!(
                    "checkpoint '{target}' was already restored (use --force to re-apply)"
                ));
            }
            target.to_string()
        };

        let mut target_entries: Vec<&ManifestEntry> = entries
            .iter()
            .filter(|e| {
                e.cp_id == target_id
                    && path_filter
                        .map(|pf| paths_match(&e.path, pf))
                        .unwrap_or(true)
            })
            .collect();
        if target_entries.is_empty() {
            let suffix = path_filter
                .map(|pf| format!(" matching '{}'", show(pf)))
                .unwrap_or_default();
            return Err(format!("no entries in checkpoint '{target_id}'{suffix}"));
        }

        // Latest active (unrestored, or target itself when forced) entry per path.
        let mut latest_active_for_path: BTreeMap<String, &ManifestEntry> = BTreeMap::new();
        for e in &entries {
            if !restored.contains(&e.cp_id) || e.cp_id == target_id {
                let k = path_key(&e.path);
                let replace = latest_active_for_path
                    .get(&k)
                    .map(|prev| e.seq >= prev.seq)
                    .unwrap_or(true);
                if replace {
                    latest_active_for_path.insert(k, e);
                }
            }
        }

        // Sort descending by seq so multiple edits in one checkpoint unwind in reverse seq order.
        target_entries.sort_by(|a, b| b.seq.cmp(&a.seq));

        let mut conflict_reasons: BTreeMap<String, String> = BTreeMap::new();
        let mut checked_paths: HashSet<String> = HashSet::new();
        for e in &target_entries {
            let key = path_key(&e.path);
            if !checked_paths.insert(key.clone()) || e.secret_skipped || force {
                continue;
            }
            let Some(latest) = latest_active_for_path.get(&key) else {
                continue;
            };
            if latest.cp_id != target_id {
                conflict_reasons.insert(
                    key,
                    format!("modified by newer checkpoint {}", latest.cp_id),
                );
                continue;
            }
            let p = Path::new(&e.path);
            let disk_sha = if fs::symlink_metadata(p).is_ok() {
                Some(sha256_file(p)?)
            } else {
                None
            };
            if disk_sha != latest.post_sha256 {
                let reason = match (disk_sha, &latest.post_sha256) {
                    (None, Some(_)) => "file was deleted outside checkpoint".to_string(),
                    (Some(_), Some(_)) => "file was modified outside checkpoint".to_string(),
                    _ => "file state differs from checkpoint".to_string(),
                };
                conflict_reasons.insert(key, reason);
            }
        }

        let mut report = RestoreReport {
            cp_id: target_id.clone(),
            restored: Vec::new(),
            conflicts: Vec::new(),
            secret_skipped: Vec::new(),
            steps_unwound: 0,
        };
        let mut reported_conflicts: HashSet<String> = HashSet::new();
        let mut reported_secrets: HashSet<String> = HashSet::new();
        let mut restored_index: BTreeMap<String, usize> = BTreeMap::new();

        for e in target_entries {
            let key = path_key(&e.path);
            if e.secret_skipped {
                if reported_secrets.insert(key) {
                    report.secret_skipped.push(e.path.clone());
                }
                continue;
            }
            if let Some(reason) = conflict_reasons.get(&key) {
                if reported_conflicts.insert(key) {
                    report.conflicts.push(RestoreConflict {
                        path: e.path.clone(),
                        reason: reason.clone(),
                    });
                }
                continue;
            }

            let p = Path::new(&e.path);
            let action = if !e.existed {
                if fs::symlink_metadata(p).is_ok() {
                    fs::remove_file(p).map_err(|err| format!("{}: {err}", show(p)))?;
                    RestoreAction::RemovedNewFile
                } else {
                    RestoreAction::AlreadyAbsent
                }
            } else {
                let blob_name = e
                    .blob
                    .as_deref()
                    .ok_or_else(|| format!("missing blob reference for {}", e.path))?;
                let blob_path = self
                    .blobs_dir()
                    .join(blob_name.strip_prefix("blobs/").unwrap_or(blob_name));
                let bytes = fs::read(&blob_path)
                    .map_err(|err| format!("missing checkpoint blob {}: {err}", show(&blob_path)))?;
                write_atomic(p, &bytes)?;
                RestoreAction::Restored
            };

            report.steps_unwound += 1;
            if let Some(&idx) = restored_index.get(&key) {
                report.restored[idx].action = action;
            } else {
                restored_index.insert(key, report.restored.len());
                report.restored.push(RestoredFile {
                    path: e.path.clone(),
                    action,
                });
            }
        }

        if path_filter.is_none() && report.conflicts.is_empty() {
            self.mark_restored(&target_id)?;
        }

        Ok(report)
    }
}

fn format_file_diff(cp_id: &str, path: &str, pre: Option<&[u8]>, cur: Option<&[u8]>) -> String {
    let old_label = if pre.is_some() {
        format!("{path} (before {cp_id})")
    } else {
        "/dev/null".to_string()
    };
    let new_label = if cur.is_some() {
        format!("{path} (current)")
    } else {
        "/dev/null".to_string()
    };

    let pre_bytes = pre.unwrap_or(&[]);
    let cur_bytes = cur.unwrap_or(&[]);
    if pre.is_some() == cur.is_some() && pre_bytes == cur_bytes {
        return format!("--- {old_label}\n+++ {new_label}\n(no net changes on disk)");
    }
    let (Ok(old_s), Ok(new_s)) = (std::str::from_utf8(pre_bytes), std::str::from_utf8(cur_bytes)) else {
        return format!(
            "--- {old_label}\n+++ {new_label}\n(binary files differ: {} bytes -> {} bytes)",
            pre_bytes.len(),
            cur_bytes.len()
        );
    };

    let old_lines: Vec<&str> = old_s.lines().collect();
    let new_lines: Vec<&str> = new_s.lines().collect();
    let mut body = Vec::new();
    body.push(format!("--- {old_label}"));
    body.push(format!("+++ {new_label}"));

    let mut prefix = 0;
    while prefix < old_lines.len() && prefix < new_lines.len() && old_lines[prefix] == new_lines[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < (old_lines.len() - prefix)
        && suffix < (new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..old_lines.len() - suffix];
    let new_mid = &new_lines[prefix..new_lines.len() - suffix];
    let ctx_before = prefix.saturating_sub(3);
    let ctx_after_end = (old_lines.len() - suffix + 3).min(old_lines.len());
    let old_start = ctx_before + 1;
    let old_count = (ctx_after_end - ctx_before).max(old_mid.len());
    let new_start = ctx_before + 1;
    let new_count = (prefix - ctx_before) + new_mid.len() + (ctx_after_end - (old_lines.len() - suffix));
    body.push(format!("@@ -{old_start},{old_count} +{new_start},{new_count} @@"));

    for line in &old_lines[ctx_before..prefix] {
        body.push(format!(" {line}"));
    }
    if old_mid.len() * new_mid.len() <= 200_000 {
        let m = old_mid.len();
        let n = new_mid.len();
        let mut dp = vec![0usize; (m + 1) * (n + 1)];
        let stride = n + 1;
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * stride + j] = if old_mid[i] == new_mid[j] {
                    dp[(i + 1) * stride + (j + 1)] + 1
                } else {
                    dp[(i + 1) * stride + j].max(dp[i * stride + (j + 1)])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < m && j < n {
            if old_mid[i] == new_mid[j] {
                body.push(format!(" {}", old_mid[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * stride + j] >= dp[i * stride + (j + 1)] {
                body.push(format!("-{}", old_mid[i]));
                i += 1;
            } else {
                body.push(format!("+{}", new_mid[j]));
                j += 1;
            }
        }
        while i < m {
            body.push(format!("-{}", old_mid[i]));
            i += 1;
        }
        while j < n {
            body.push(format!("+{}", new_mid[j]));
            j += 1;
        }
    } else {
        for line in old_mid {
            body.push(format!("-{line}"));
        }
        for line in new_mid {
            body.push(format!("+{line}"));
        }
    }
    for line in &old_lines[(old_lines.len() - suffix)..ctx_after_end] {
        body.push(format!(" {line}"));
    }

    body.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{run, test_scratch_dir, Ctx, Mode};
    use std::rc::Rc;

    fn scratch(name: &str) -> PathBuf {
        let d = test_scratch_dir(name);
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn a(json: &str) -> Value {
        pjson::parse(json).unwrap()
    }

    #[test]
    fn conflict_unedited_new_file_and_reverse_seq_unwind() {
        let base = scratch("cp-core");
        let ws = base.join("ws");
        let cp_dir = base.join("checkpoints/test-1");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("a.txt"), "alpha\n").unwrap();
        fs::write(ws.join("b.txt"), "beta-orig\r\n\0bin").unwrap();

        let store = Rc::new(CheckpointStore::new(&cp_dir));
        let mut ctx = Ctx::new(&ws, Mode::WorkspaceWrite, base.join("scratch"), Box::new(|_| true)).unwrap();
        ctx.checkpoint = Some(Rc::clone(&store));

        // Turn 1: edit A twice, edit B once, create nested new file C
        store.begin_turn();
        run(&ctx, "edit", &a(r#"{"path":"a.txt","old_text":"alpha","new_text":"alpha-1"}"#)).unwrap();
        run(&ctx, "edit", &a(r#"{"path":"a.txt","old_text":"alpha-1","new_text":"alpha-2"}"#)).unwrap();
        run(&ctx, "write", &a(r#"{"path":"b.txt","content":"beta-changed"}"#)).unwrap();
        fs::create_dir_all(ws.join("nested")).unwrap();
        fs::write(ws.join("nested/keep.txt"), "keep").unwrap();
        run(&ctx, "write", &a(r#"{"path":"nested/c.txt","content":"new-file"}"#)).unwrap();

        // User edits A externally after checkpoint
        fs::write(ws.join("a.txt"), "user-edited-a\n").unwrap();

        let r1 = store.restore("last", None, false).unwrap();
        assert_eq!(r1.cp_id, "cp-0001");
        assert_eq!(r1.conflicts.len(), 1);
        assert!(r1.conflicts[0].path.ends_with("a.txt"));
        // A keeps user text
        assert_eq!(fs::read_to_string(ws.join("a.txt")).unwrap(), "user-edited-a\n");
        // B restores byte-exact
        assert_eq!(fs::read(ws.join("b.txt")).unwrap(), b"beta-orig\r\n\0bin");
        // Newly created C is removed, non-empty parent dir nested/ stays
        assert!(!ws.join("nested/c.txt").exists());
        assert!(ws.join("nested/keep.txt").exists());

        // --force overrides conflict on A and unwinds multiple edits in reverse seq order
        let r2 = store.restore("cp-0001", Some(&ws.join("a.txt")), true).unwrap();
        assert!(r2.conflicts.is_empty());
        assert_eq!(r2.steps_unwound, 2);
        assert_eq!(fs::read_to_string(ws.join("a.txt")).unwrap(), "alpha\n");
    }

    #[test]
    fn secret_file_is_skipped_and_never_restored() {
        let base = scratch("cp-secret");
        let ws = base.join("ws");
        let cp_dir = base.join("checkpoints/test-sec");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join(".env"), "API_KEY=old\n").unwrap();

        let store = Rc::new(CheckpointStore::new(&cp_dir));
        let mut ctx = Ctx::new(&ws, Mode::WorkspaceWrite, base.join("scratch"), Box::new(|_| true)).unwrap();
        ctx.checkpoint = Some(Rc::clone(&store));

        run(&ctx, "write", &a(r#"{"path":".env","content":"API_KEY=new\n"}"#)).unwrap();

        let entries = store.entries().unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].secret_skipped);
        assert_eq!(entries[0].blob, None);
        assert_eq!(entries[0].pre_sha256, None);
        assert_eq!(entries[0].post_sha256, None);
        // No blob file written in blobs/
        let blob_count = fs::read_dir(store.blobs_dir())
            .map(|rd| rd.count())
            .unwrap_or(0);
        assert_eq!(blob_count, 0);

        // Even with force=true, secret_skipped entries are never restored
        let rep = store.restore("last", None, true).unwrap();
        assert!(rep.restored.is_empty());
        assert_eq!(rep.secret_skipped.len(), 1);
        assert_eq!(fs::read_to_string(ws.join(".env")).unwrap(), "API_KEY=new\n");
    }

    #[test]
    fn failed_edits_and_writes_record_nothing() {
        let base = scratch("cp-fail");
        let ws = base.join("ws");
        let cp_dir = base.join("checkpoints/test-fail");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("f.txt"), "dup\ndup\n").unwrap();

        let store = Rc::new(CheckpointStore::new(&cp_dir));
        let mut ctx = Ctx::new(&ws, Mode::WorkspaceWrite, base.join("scratch"), Box::new(|_| false)).unwrap();
        ctx.checkpoint = Some(Rc::clone(&store));

        // 0 matches
        assert!(run(&ctx, "edit", &a(r#"{"path":"f.txt","old_text":"missing","new_text":"x"}"#)).is_err());
        // 2 matches
        assert!(run(&ctx, "edit", &a(r#"{"path":"f.txt","old_text":"dup","new_text":"x"}"#)).is_err());
        // empty old_text
        assert!(run(&ctx, "edit", &a(r#"{"path":"f.txt","old_text":"","new_text":"x"}"#)).is_err());
        // permission denied
        assert!(run(&ctx, "write", &a(r#"{"path":"../escape.txt","content":"x"}"#)).is_err());

        assert!(!store.manifest_path().exists());
        assert!(store.entries().unwrap().is_empty());
        assert!(store.list().unwrap().is_empty());
    }

    #[test]
    fn multi_turn_list_diff_and_sequential_undo() {
        let base = scratch("cp-turns");
        let ws = base.join("ws");
        let cp_dir = base.join("checkpoints/test-turns");
        fs::create_dir_all(&ws).unwrap();
        fs::write(ws.join("m.txt"), "v0\n").unwrap();

        let store = Rc::new(CheckpointStore::new(&cp_dir));
        let mut ctx = Ctx::new(&ws, Mode::WorkspaceWrite, base.join("scratch"), Box::new(|_| true)).unwrap();
        ctx.checkpoint = Some(Rc::clone(&store));

        store.begin_turn();
        run(&ctx, "edit", &a(r#"{"path":"m.txt","old_text":"v0","new_text":"v1"}"#)).unwrap();

        store.begin_turn();
        run(&ctx, "edit", &a(r#"{"path":"m.txt","old_text":"v1","new_text":"v2"}"#)).unwrap();

        let list = store.list().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].cp_id, "cp-0001");
        assert_eq!(list[1].cp_id, "cp-0002");

        let diff = store.diff(Some("cp-0002")).unwrap();
        assert!(diff.contains("-v1") && diff.contains("+v2"), "{diff}");

        // Restore last -> cp-0002 (v2 -> v1)
        let r2 = store.restore("last", None, false).unwrap();
        assert_eq!(r2.cp_id, "cp-0002");
        assert_eq!(fs::read_to_string(ws.join("m.txt")).unwrap(), "v1\n");

        // Restore last again -> cp-0001 (v1 -> v0)
        let r1 = store.restore("last", None, false).unwrap();
        assert_eq!(r1.cp_id, "cp-0001");
        assert_eq!(fs::read_to_string(ws.join("m.txt")).unwrap(), "v0\n");
    }
}
