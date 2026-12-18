// Engineered by uncoalesced
use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub use tools::write_atomic;

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Debug, Clone, PartialEq)]
pub struct LedgerEntry {
    pub id: String,
    pub topic: String,
    pub covers: Vec<String>,
    pub origin: String,
    pub status: String,
    pub updated_at: u64,
    pub content_sha256: String,
    pub verified_commit: Option<String>,
}

pub fn read_ledger(mem_dir: &Path) -> Result<Vec<LedgerEntry>, String> {
    LedgerEntry::read_ledger(mem_dir)
}

impl LedgerEntry {
    pub fn read_ledger(mem_dir: &Path) -> Result<Vec<LedgerEntry>, String> {
        let path = mem_dir.join("ledger.txt");
        if !path.exists() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let mut entries = Vec::new();
        for line in content.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = line.split('|').collect();
            if parts.len() < 7 {
                continue;
            }
            let id = parts[0].to_string();
            let topic = parts[1].to_string();
            let covers_csv = parts[2];
            let covers = if covers_csv.is_empty() {
                Vec::new()
            } else {
                covers_csv.split(',').map(|s| s.to_string()).collect()
            };
            let origin = parts[3].to_string();
            let status = parts[4].to_string();
            let updated_at = parts[5].parse().unwrap_or(0);
            let content_sha256 = parts[6].to_string();
            let verified_commit = parts
                .get(7)
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(str::to_string);

            entries.push(LedgerEntry {
                id,
                topic,
                covers,
                origin,
                status,
                updated_at,
                content_sha256,
                verified_commit,
            });
        }
        Ok(entries)
    }

    pub fn write_ledger(mem_dir: &Path, entries: &[LedgerEntry]) -> Result<(), String> {
        let path = mem_dir.join("ledger.txt");
        let sanitize = |s: &str| -> String {
            s.chars()
                .map(|c| match c {
                    '|' | '\r' | '\n' => ' ',
                    _ => c,
                })
                .collect()
        };
        let mut lines = String::new();
        for e in entries {
            let covers_csv = sanitize(&e.covers.join(","));
            let line = format!(
                "{}|{}|{}|{}|{}|{}|{}|{}\n",
                e.id,
                sanitize(&e.topic),
                covers_csv,
                sanitize(&e.origin),
                sanitize(&e.status),
                e.updated_at,
                e.content_sha256,
                sanitize(e.verified_commit.as_deref().unwrap_or(""))
            );
            lines.push_str(&line);
        }
        write_atomic(&path, lines.as_bytes())
    }

    pub fn upsert_ledger(mem_dir: &Path, entry: LedgerEntry) -> Result<(), String> {
        let mut entries = Self::read_ledger(mem_dir)?;
        let mut found = false;
        for e in &mut entries {
            if e.id == entry.id {
                *e = entry.clone();
                found = true;
                break;
            }
        }
        if !found {
            entries.push(entry);
        }
        Self::write_ledger(mem_dir, &entries)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PmdSection {
    pub name: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PmdModule {
    pub id: String,
    pub topic: String,
    pub origin: String,
    pub covers: Vec<String>,
    pub sections: Vec<PmdSection>,
}

pub fn valid_id(id: &str) -> bool {
    if id.is_empty() || id.len() > 64 {
        return false;
    }
    id.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub fn parse_pmd(text: &str) -> Result<PmdModule, String> {
    let mut id = String::new();
    let mut topic = String::new();
    let mut origin = String::new();
    let mut covers = Vec::new();
    let mut sections = Vec::new();

    let mut lines = text.lines().peekable();

    // Optional YAML-like frontmatter
    if let Some(&first_line) = lines.peek() {
        if first_line.trim() == "---" {
            lines.next(); // consume ---
            while let Some(line) = lines.next() {
                let line_str = line.trim();
                if line_str == "---" {
                    break;
                }
                if let Some(idx) = line_str.find(':') {
                    let key = line_str[..idx].trim();
                    let val = line_str[idx + 1..].trim();
                    match key {
                        "id" => id = val.to_string(),
                        "topic" => topic = val.to_string(),
                        "origin" => origin = val.to_string(),
                        "covers" => {
                            if val.starts_with('[') && val.ends_with(']') {
                                let inner = &val[1..val.len() - 1];
                                covers = inner
                                    .split(',')
                                    .map(|s| s.trim().trim_matches('"').trim_matches('\'').to_string())
                                    .filter(|s| !s.is_empty())
                                    .collect();
                            } else {
                                covers = val
                                    .split(',')
                                    .map(|s| s.trim().to_string())
                                    .filter(|s| !s.is_empty())
                                    .collect();
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    let mut current_sec_name: Option<String> = None;
    let mut current_sec_body = String::new();

    for line in lines {
        if line.starts_with("## ") {
            if let Some(sec_name) = current_sec_name.take() {
                sections.push(PmdSection {
                    name: sec_name,
                    body: current_sec_body.trim().to_string(),
                });
                current_sec_body = String::new();
            }
            current_sec_name = Some(line[3..].trim().to_string());
        } else {
            if current_sec_name.is_some() {
                current_sec_body.push_str(line);
                current_sec_body.push('\n');
            }
        }
    }

    if let Some(sec_name) = current_sec_name {
        sections.push(PmdSection {
            name: sec_name,
            body: current_sec_body.trim().to_string(),
        });
    }

    // Fails if no non-empty sections exist
    let non_empty_count = sections.iter().filter(|s| !s.body.is_empty()).count();
    if non_empty_count == 0 {
        return Err("PMD module must have at least one non-empty section".to_string());
    }

    Ok(PmdModule {
        id,
        topic,
        origin,
        covers,
        sections,
    })
}

pub fn render_pmd(m: &PmdModule) -> String {
    let mut out = String::new();
    out.push_str("---\n");
    out.push_str(&format!("id: {}\n", m.id));
    out.push_str(&format!("topic: {}\n", m.topic));
    out.push_str(&format!("origin: {}\n", m.origin));
    let covers_quoted: Vec<String> = m.covers.iter().map(|c| format!("\"{}\"", c)).collect();
    out.push_str(&format!("covers: [{}]\n", covers_quoted.join(", ")));
    out.push_str("---\n\n");

    for sec in &m.sections {
        out.push_str(&format!("## {}\n", sec.name));
        if !sec.body.is_empty() {
            out.push_str(&sec.body);
            out.push('\n');
        }
        out.push('\n');
    }
    out
}

pub fn read_pmd(mem_dir: &Path, id: &str) -> Result<(PmdModule, String), String> {
    if !valid_id(id) {
        return Err(format!("invalid module id: {}", id));
    }
    let path = mem_dir.join("modules").join(format!("{}.pmd", id));
    if !path.exists() {
        return Err(format!("PMD file not found for id: {}", id));
    }
    let raw = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let parsed = parse_pmd(&raw)?;
    Ok((parsed, raw))
}

pub fn read_deps(mem_dir: &Path, id: &str) -> Result<Vec<(String, String)>, String> {
    let path = mem_dir.join("modules").join(format!("{}.deps", id));
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut deps = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 {
            deps.push((parts[0].to_string(), parts[1].to_string()));
        }
    }
    Ok(deps)
}

pub fn write_deps(mem_dir: &Path, id: &str, deps: &[(String, String)]) -> Result<(), String> {
    let modules_dir = mem_dir.join("modules");
    let path = modules_dir.join(format!("{}.deps", id));
    let mut content = String::new();
    for (path_str, sha) in deps {
        content.push_str(&format!("{}\t{}\n", path_str, sha));
    }
    write_atomic(&path, content.as_bytes())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Freshness {
    Fresh,
    Stale(usize),
    Missing(usize),
    Unverified,
}

fn live_sha256_cached(
    root: &Path,
    rel_path: &str,
    cache: &mut HashMap<String, Option<String>>,
) -> Option<String> {
    if let Some(cached) = cache.get(rel_path) {
        return cached.clone();
    }
    let target_path = root.join(rel_path);
    let sha = if target_path.exists() {
        crate::hash::sha256_file(&target_path).ok()
    } else {
        None
    };
    cache.insert(rel_path.to_string(), sha.clone());
    sha
}

pub fn check_module_freshness(root: &Path, mem_dir: &Path, entry: &LedgerEntry) -> Freshness {
    let mut cache = HashMap::new();
    check_module_freshness_cached(root, mem_dir, entry, &mut cache)
}

pub fn check_module_freshness_cached(
    root: &Path,
    mem_dir: &Path,
    entry: &LedgerEntry,
    cache: &mut HashMap<String, Option<String>>,
) -> Freshness {
    // 1. Check if modules/<id>.pmd sha256 matches entry.content_sha256
    let pmd_path = mem_dir.join("modules").join(format!("{}.pmd", entry.id));
    if pmd_path.exists() {
        if let Ok(bytes) = fs::read(&pmd_path) {
            let current_sha = crate::hash::sha256_hex(&bytes);
            if !entry.content_sha256.is_empty() && current_sha != entry.content_sha256 {
                return Freshness::Unverified;
            }
        }
    }

    // 2. Check every (rel_path, recorded_sha) in .deps
    let deps = match read_deps(mem_dir, &entry.id) {
        Ok(d) => d,
        Err(_) => return Freshness::Fresh,
    };

    let mut missing_count = 0;
    let mut stale_count = 0;

    for (rel_path, recorded_sha) in deps {
        match live_sha256_cached(root, &rel_path, cache) {
            Some(live_sha) => {
                if live_sha != recorded_sha {
                    stale_count += 1;
                }
            }
            None => {
                missing_count += 1;
            }
        }
    }

    if missing_count > 0 {
        Freshness::Missing(missing_count)
    } else if stale_count > 0 {
        Freshness::Stale(stale_count)
    } else {
        Freshness::Fresh
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Anchor {
    pub path: String,
    pub symbol: Option<String>,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fact {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub body: String,
    pub rationale: String,
    pub anchors: Vec<Anchor>,
    pub tags: Vec<String>,
    pub origin: String,
    pub status: String,
    pub created_at: u64,
    pub supersedes: Option<String>,
    pub certainty: String,
    pub verified_commit: Option<String>,
}

pub fn normalize_certainty(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "verified" => "verified".into(),
        "inferred" => "inferred".into(),
        "user-decided" | "user_decided" => "user-decided".into(),
        "temporary" => "temporary".into(),
        "unclassified" => "unclassified".into(),
        other if !other.is_empty() => other.to_string(),
        _ => "unclassified".into(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEvent {
    pub ts: u64,
    pub target_id: String,
    pub action: String,
    pub origin: String,
    pub commit: Option<String>,
    pub prev_status: Option<String>,
    pub new_status: Option<String>,
    pub reason: String,
}

impl HistoryEvent {
    pub fn to_json(&self) -> pjson::Value {
        pjson::obj([
            ("ts", (self.ts as i64).into()),
            ("target_id", self.target_id.as_str().into()),
            ("action", self.action.as_str().into()),
            ("origin", self.origin.as_str().into()),
            (
                "commit",
                self.commit.as_deref().map(pjson::Value::from).unwrap_or(pjson::Value::Null),
            ),
            (
                "prev_status",
                self.prev_status.as_deref().map(pjson::Value::from).unwrap_or(pjson::Value::Null),
            ),
            (
                "new_status",
                self.new_status.as_deref().map(pjson::Value::from).unwrap_or(pjson::Value::Null),
            ),
            ("reason", self.reason.as_str().into()),
        ])
    }

    pub fn from_json(v: &pjson::Value) -> Result<Self, String> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let opt = |k: &str| {
            v.get(k)
                .and_then(|x| x.as_str())
                .map(str::trim)
                .filter(|x| !x.is_empty())
                .map(str::to_string)
        };
        Ok(Self {
            ts: v.get("ts").and_then(|x| x.as_int()).unwrap_or(0).max(0) as u64,
            target_id: s("target_id"),
            action: s("action"),
            origin: s("origin"),
            commit: opt("commit"),
            prev_status: opt("prev_status"),
            new_status: opt("new_status"),
            reason: s("reason"),
        })
    }
}

pub fn append_history(mem_dir: &Path, ev: &HistoryEvent) -> Result<(), String> {
    fs::create_dir_all(mem_dir).map_err(|e| e.to_string())?;
    let path = mem_dir.join("history.jsonl");
    let mut f = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(|e| format!("{}: {e}", tools::show(&path)))?;
    writeln!(f, "{}", pjson::dumps(&ev.to_json())).map_err(|e| format!("{}: {e}", tools::show(&path)))
}

pub fn read_history(mem_dir: &Path) -> Result<Vec<HistoryEvent>, String> {
    let path = mem_dir.join("history.jsonl");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for line in content.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') {
            continue;
        }
        if let Ok(val) = pjson::parse(t) {
            if let Ok(ev) = HistoryEvent::from_json(&val) {
                out.push(ev);
            }
        }
    }
    Ok(out)
}

impl Fact {
    pub fn to_json(&self) -> pjson::Value {
        let anchors = pjson::Value::Arr(
            self.anchors
                .iter()
                .map(|a| {
                    pjson::obj([
                        ("path", a.path.as_str().into()),
                        (
                            "symbol",
                            match &a.symbol {
                                Some(s) => s.as_str().into(),
                                None => pjson::Value::Null,
                            },
                        ),
                        ("sha256", a.sha256.as_str().into()),
                    ])
                })
                .collect(),
        );
        pjson::obj([
            ("id", self.id.as_str().into()),
            ("kind", self.kind.as_str().into()),
            ("title", self.title.as_str().into()),
            ("body", self.body.as_str().into()),
            ("rationale", self.rationale.as_str().into()),
            ("anchors", anchors),
            ("tags", pjson::strs(&self.tags)),
            ("origin", self.origin.as_str().into()),
            ("status", self.status.as_str().into()),
            ("created_at", (self.created_at as i64).into()),
            (
                "supersedes",
                match &self.supersedes {
                    Some(s) => s.as_str().into(),
                    None => pjson::Value::Null,
                },
            ),
            (
                "certainty",
                if self.certainty.trim().is_empty() {
                    "unclassified".into()
                } else {
                    self.certainty.as_str().into()
                },
            ),
            (
                "verified_commit",
                match &self.verified_commit {
                    Some(c) => c.as_str().into(),
                    None => pjson::Value::Null,
                },
            ),
        ])
    }

    pub fn from_json(v: &pjson::Value) -> Result<Self, String> {
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
        let anchors = match v.get("anchors") {
            Some(pjson::Value::Arr(arr)) => arr
                .iter()
                .filter_map(|a| {
                    let path = a.get("path")?.as_str()?.to_string();
                    let symbol = a.get("symbol").and_then(|x| x.as_str()).map(|x| x.to_string());
                    let sha256 = a.get("sha256").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    Some(Anchor { path, symbol, sha256 })
                })
                .collect(),
            _ => Vec::new(),
        };
        let tags = match v.get("tags") {
            Some(pjson::Value::Arr(arr)) => {
                arr.iter().filter_map(|x| x.as_str().map(|t| t.to_string())).collect()
            }
            _ => Vec::new(),
        };
        let created_at = v.get("created_at").and_then(|x| x.as_int()).unwrap_or(0).max(0) as u64;
        let supersedes = v.get("supersedes").and_then(|x| x.as_str()).map(|x| x.to_string());
        let certainty = v
            .get("certainty")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(normalize_certainty)
            .unwrap_or_else(|| "unclassified".to_string());
        let verified_commit = v
            .get("verified_commit")
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .map(str::to_string);
        Ok(Fact {
            id: s("id"),
            kind: s("kind"),
            title: s("title"),
            body: s("body"),
            rationale: s("rationale"),
            anchors,
            tags,
            origin: s("origin"),
            status: s("status"),
            created_at,
            supersedes,
            certainty,
            verified_commit,
        })
    }
}

pub fn read_facts(mem_dir: &Path) -> Result<Vec<Fact>, String> {
    let path = mem_dir.join("facts.jsonl");
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content = fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut facts = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Ok(val) = pjson::parse(line) {
            if let Ok(fact) = Fact::from_json(&val) {
                facts.push(fact);
            }
        }
    }
    Ok(facts)
}

pub fn write_facts(mem_dir: &Path, facts: &[Fact]) -> Result<(), String> {
    let path = mem_dir.join("facts.jsonl");
    let mut content = String::new();
    for f in facts {
        content.push_str(&pjson::dumps(&f.to_json()));
        content.push('\n');
    }
    write_atomic(&path, content.as_bytes())
}

pub fn append_fact(mem_dir: &Path, mut fact: Fact, root: &Path) -> Result<Fact, String> {
    let mut facts = read_facts(mem_dir)?;

    // Assign ID like F001 if empty
    if fact.id.is_empty() {
        let mut max_num = 0;
        for f in &facts {
            if f.id.starts_with('F') {
                if let Ok(num) = f.id[1..].parse::<usize>() {
                    if num > max_num {
                        max_num = num;
                    }
                }
            }
        }
        fact.id = format!("F{:03}", max_num + 1);
    }

    // Mark superseded fact status = "superseded" and collect history events
    let mut superseded_events: Vec<HistoryEvent> = Vec::new();
    let ts = now_secs();
    let commit = fact
        .verified_commit
        .clone()
        .or_else(|| crate::git::head_short(root));
    fact.verified_commit = commit.clone();
    if fact.certainty.trim().is_empty() {
        fact.certainty = "inferred".to_string();
    } else {
        fact.certainty = normalize_certainty(&fact.certainty);
    }

    if let Some(ref sup_id) = fact.supersedes {
        for f in &mut facts {
            if f.id == *sup_id {
                let prev = f.status.clone();
                f.status = "superseded".to_string();
                superseded_events.push(HistoryEvent {
                    ts,
                    target_id: f.id.clone(),
                    action: "superseded".into(),
                    origin: fact.origin.clone(),
                    commit: commit.clone(),
                    prev_status: Some(prev),
                    new_status: Some("superseded".into()),
                    reason: format!("superseded by {}", fact.id),
                });
            }
        }
    }

    // Stamp live sha256 on anchors unless secret file
    for anchor in &mut fact.anchors {
        if tools::is_secret_file(Path::new(&anchor.path)) {
            continue;
        }
        let full_path = root.join(&anchor.path);
        if full_path.exists() {
            if let Ok(sha) = crate::hash::sha256_file(&full_path) {
                anchor.sha256 = sha;
            }
        }
    }

    fact.created_at = ts;
    if fact.status.is_empty() {
        fact.status = "active".to_string();
    }

    facts.push(fact.clone());
    write_facts(mem_dir, &facts)?;
    for ev in superseded_events {
        let _ = append_history(mem_dir, &ev);
    }
    let _ = append_history(
        mem_dir,
        &HistoryEvent {
            ts,
            target_id: fact.id.clone(),
            action: "record".into(),
            origin: fact.origin.clone(),
            commit,
            prev_status: None,
            new_status: Some(fact.status.clone()),
            reason: fact.rationale.clone(),
        },
    );
    Ok(fact)
}

pub fn check_fact_freshness(root: &Path, fact: &Fact) -> Freshness {
    let mut cache = HashMap::new();
    check_fact_freshness_cached(root, fact, &mut cache)
}

pub fn check_fact_freshness_cached(
    root: &Path,
    fact: &Fact,
    cache: &mut HashMap<String, Option<String>>,
) -> Freshness {
    let mut modified_count = 0;
    let mut missing_count = 0;

    for anchor in &fact.anchors {
        if tools::is_secret_file(Path::new(&anchor.path)) {
            continue;
        }
        match live_sha256_cached(root, &anchor.path, cache) {
            None => {
                missing_count += 1;
            }
            Some(live_sha) => {
                if !anchor.sha256.is_empty() && live_sha != anchor.sha256 {
                    modified_count += 1;
                }
            }
        }
    }

    if missing_count > 0 {
        Freshness::Missing(missing_count)
    } else if modified_count > 0 {
        Freshness::Stale(modified_count)
    } else {
        Freshness::Fresh
    }
}

pub fn export_facts_jsonl(mem_dir: &Path) -> Result<String, String> {
    let facts = read_facts(mem_dir)?;
    let mut out = String::new();
    for f in facts {
        out.push_str(&pjson::dumps(&f.to_json()));
        out.push('\n');
    }
    Ok(out)
}

pub fn import_facts_jsonl(mem_dir: &Path, root: &Path, jsonl: &str) -> Result<usize, String> {
    let mut count = 0;
    for line in jsonl.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Ok(val) = pjson::parse(line) {
            if let Ok(fact) = Fact::from_json(&val) {
                append_fact(mem_dir, fact, root)?;
                count += 1;
            }
        }
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_store_and_pmd() {
        let scratch = &tools::test_scratch_dir("pmem_store_test");
        let _ = fs::remove_dir_all(scratch);
        fs::create_dir_all(scratch).unwrap();

        // Atomic write + overwrite test
        let test_file = scratch.join("atomic.txt");
        write_atomic(&test_file, b"hello world").unwrap();
        assert_eq!(fs::read_to_string(&test_file).unwrap(), "hello world");
        write_atomic(&test_file, b"overwritten atomically").unwrap();
        assert_eq!(fs::read_to_string(&test_file).unwrap(), "overwritten atomically");

        // Ledger test
        let entry = LedgerEntry {
            id: "test_mod".to_string(),
            topic: "Testing".to_string(),
            covers: vec!["a.rs".to_string(), "b.rs".to_string()],
            origin: "unit_test".to_string(),
            status: "active".to_string(),
            updated_at: 12345,
            content_sha256: "abc123sha".to_string(),
            verified_commit: Some("dead123".to_string()),
        };
        LedgerEntry::upsert_ledger(scratch, entry.clone()).unwrap();
        let ledger = LedgerEntry::read_ledger(scratch).unwrap();
        assert_eq!(ledger.len(), 1);
        assert_eq!(ledger[0].id, "test_mod");
        assert_eq!(ledger[0].covers, vec!["a.rs".to_string(), "b.rs".to_string()]);

        // PMD parse/render test
        let pmd_text = "---\nid: test_mod\ntopic: Testing PMD\norigin: unit_test\ncovers: [\"a.rs\"]\n---\n\n## Overview\nThis is a test section with some content.\n";
        let parsed = parse_pmd(pmd_text).unwrap();
        assert_eq!(parsed.id, "test_mod");
        assert_eq!(parsed.sections.len(), 1);
        assert_eq!(parsed.sections[0].name, "Overview");

        let rendered = render_pmd(&parsed);
        assert!(rendered.contains("id: test_mod"));
        assert!(rendered.contains("## Overview"));

        // Path traversal guard + ledger pipe/newline sanitization
        assert!(read_pmd(scratch, "../escape").is_err());
        let dirty_entry = LedgerEntry {
            id: "pipe_mod".to_string(),
            topic: "Auth | Tokens\nNext".to_string(),
            covers: vec!["x.rs".to_string()],
            origin: "cli|test".to_string(),
            status: "FRESH".to_string(),
            updated_at: 99,
            content_sha256: "deadbeef".to_string(),
            verified_commit: None,
        };
        LedgerEntry::upsert_ledger(scratch, dirty_entry).unwrap();
        let after = LedgerEntry::read_ledger(scratch).unwrap();
        let row = after.iter().find(|e| e.id == "pipe_mod").unwrap();
        assert_eq!(row.content_sha256, "deadbeef");
        assert!(!row.topic.contains('|') && !row.topic.contains('\n'));

        let _ = fs::remove_dir_all(scratch);
    }
}
