// Engineered by uncoalesced
//! `pmem`: zero-dependency executable project memory engine (`kind=data`).

pub mod bm25;
pub mod build;
pub mod compact;
pub mod format;
pub mod git;
pub mod hash;
pub mod indexer;
pub mod parse;
pub mod rank;
pub mod root;
pub mod store;
pub mod write;

pub use tools::test_scratch_dir;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct MemoryConfig {
    pub enabled: bool,
    pub default_budget: usize,
    pub small_bypass_tokens: usize,
    pub max_untrusted_ratio: f64,
    pub cochange_commits: usize,
}

impl Default for MemoryConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            default_budget: 1600,
            small_bypass_tokens: 6000,
            max_untrusted_ratio: 0.25,
            cochange_commits: 200,
        }
    }
}

/// Rebuild BM25 index over indexed files, active `.pmd` modules, and active facts.
pub fn rebuild_bm25(mem_dir: &Path, graph: &indexer::GraphData) -> Result<bm25::Bm25Index, String> {
    let mut docs: Vec<(String, String)> = Vec::new();
    for f in &graph.files {
        let syms: Vec<&str> = f.symbols.iter().map(|s| s.name.as_str()).collect();
        docs.push((format!("file:{}", f.path), format!("{} {}", f.path, syms.join(" "))));
    }
    if let Ok(entries) = store::read_ledger(mem_dir) {
        for e in entries {
            if e.status == "superseded" {
                continue;
            }
            let body = store::read_pmd(mem_dir, &e.id).map(|(_, raw)| raw).unwrap_or_default();
            docs.push((format!("mod:{}", e.id), format!("{} {} {}", e.id, e.topic, body)));
        }
    }
    if let Ok(facts) = store::read_facts(mem_dir) {
        for f in facts {
            if f.status != "active" && !f.status.is_empty() {
                continue;
            }
            docs.push((
                format!("fact:{}", f.id),
                format!("{} {} {} {}", f.title, f.body, f.tags.join(" "), f.kind),
            ));
        }
    }
    let idx = bm25::Bm25Index::build(&docs);
    idx.save(mem_dir)?;
    Ok(idx)
}

pub fn init(
    root_path: &Path,
    data_dir: &Path,
    cfg: &MemoryConfig,
    write_agents_md: bool,
    write_skill_dir: Option<&Path>,
) -> Result<String, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    std::fs::create_dir_all(mem_dir.join("modules")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(mem_dir.join("index")).map_err(|e| e.to_string())?;
    let gitignore_updated = root::ensure_gitignore(&proj_root)?;
    let proj_id = root::register_project(data_dir, &proj_root)?;
    let graph = indexer::index_repo(&proj_root, &mem_dir, cfg.cochange_commits)?;
    let _ = rebuild_bm25(&mem_dir, &graph)?;

    let mut lines = vec![
        format!("initialized pmem at {}", tools::show(&mem_dir)),
        format!("project_id={} files={} edges={} rehashed={}", proj_id, graph.files.len(), graph.edges.len(), graph.rehashed),
        format!("gitignore_updated={}", gitignore_updated),
    ];
    if write_agents_md {
        let changed = build::upsert_agents_md(&proj_root)?;
        lines.push(format!("agents_md_updated={}", changed));
    }
    if let Some(dir) = write_skill_dir {
        let p = build::write_memory_skill(dir)?;
        lines.push(format!("skill_written={}", tools::show(&p)));
    }
    Ok(lines.join("\n"))
}

pub fn index(
    root_path: &Path,
    cfg: &MemoryConfig,
    dirty_only: bool,
    json: bool,
) -> Result<String, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    let _ = root::ensure_gitignore(&proj_root);
    let graph = indexer::index_repo(&proj_root, &mem_dir, cfg.cochange_commits)?;
    let _ = rebuild_bm25(&mem_dir, &graph)?;

    let dirty = build::dirty_communities(&proj_root, &mem_dir, &graph)?;
    if json {
        let dirty_arr: Vec<pjson::Value> = dirty
            .iter()
            .map(|(c, fs)| pjson::obj([("community", c.as_str().into()), ("files", pjson::strs(fs))]))
            .collect();
        let val = pjson::obj([
            ("files", (graph.files.len() as i64).into()),
            ("edges", (graph.edges.len() as i64).into()),
            ("rehashed", (graph.rehashed as i64).into()),
            ("dirty_communities", pjson::Value::Arr(dirty_arr)),
        ]);
        return Ok(pjson::dumps(&val));
    }

    let mut out = format!(
        "INDEX ok | files={} | edges={} | rehashed={} | dirty_communities={}",
        graph.files.len(),
        graph.edges.len(),
        graph.rehashed,
        dirty.len()
    );
    if dirty_only || !dirty.is_empty() {
        for (c, fs) in &dirty {
            out.push_str(&format!("\n- {} ({} files)", c, fs.len()));
        }
    }
    Ok(out)
}

pub fn recall(
    root_path: &Path,
    cfg: &MemoryConfig,
    path: Option<&str>,
    topic: Option<&str>,
    query_text: Option<&str>,
    section: Option<&str>,
    budget: Option<usize>,
    json: bool,
) -> Result<String, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    let entries = store::read_ledger(&mem_dir)?;
    let facts = store::read_facts(&mem_dir)?;
    let graph = indexer::load_graph(&mem_dir).unwrap_or_default();

    let mut hash_cache: HashMap<String, Option<String>> = HashMap::new();

    // Tier 0 router when no path/topic/query/section filter is given.
    if path.is_none() && topic.is_none() && query_text.is_none() && section.is_none() {
        let mut router_entries = Vec::new();
        for e in entries {
            if e.status == "superseded" {
                continue;
            }
            let fresh = store::check_module_freshness_cached(&proj_root, &mem_dir, &e, &mut hash_cache);
            let toks = store::read_pmd(&mem_dir, &e.id)
                .map(|(_, raw)| hash::estimate_tokens(&raw))
                .unwrap_or(0);
            router_entries.push((e, fresh, toks));
        }
        let invariants: Vec<store::Fact> = facts
            .iter()
            .filter(|f| f.status != "superseded" && f.kind == "invariant")
            .cloned()
            .collect();
        let gotchas: Vec<store::Fact> = facts
            .iter()
            .filter(|f| f.status != "superseded" && f.kind == "gotcha")
            .cloned()
            .collect();
        return Ok(format::format_tier0_router(
            graph.head.as_deref(),
            &router_entries,
            &invariants,
            &gotchas,
            json,
        ));
    }

    // Tier 1 scoped recall via 3-signal RRF (PageRank + BM25 + optional Embeddings).
    let budget_tokens = budget.unwrap_or(cfg.default_budget);
    let mut seeds: Vec<String> = Vec::new();
    if let Some(p) = path {
        let norm = p.replace('\\', "/");
        for f in &graph.files {
            if f.path == norm || f.path.ends_with(&norm) || f.path.contains(&norm) {
                seeds.push(f.path.clone());
            }
        }
    }

    let pr_ranks = rank::personalized_pagerank(&graph, &seeds, 0.85, 30);
    let mut pr_item_ranks: Vec<(String, f64)> = Vec::new();
    let pr_map: BTreeMap<&str, f64> = pr_ranks.iter().map(|(k, v)| (k.as_str(), *v)).collect();

    // Map PageRank file scores to modules and facts that cover/anchor those files.
    for e in &entries {
        if e.status == "superseded" {
            continue;
        }
        let mut score = 0.0f64;
        for c in &e.covers {
            let norm = c.replace('\\', "/");
            for (fp, s) in &pr_map {
                if *fp == norm || fp.starts_with(&norm) {
                    score += *s;
                }
            }
        }
        if let Some(t) = topic {
            if e.topic.to_ascii_lowercase().contains(&t.to_ascii_lowercase())
                || e.id.to_ascii_lowercase().contains(&t.to_ascii_lowercase())
            {
                score += 1.0;
            }
        }
        if score > 0.0 {
            pr_item_ranks.push((format!("mod:{}", e.id), score));
        }
    }
    for f in &facts {
        if f.status == "superseded" {
            continue;
        }
        let mut score = 0.0f64;
        for a in &f.anchors {
            if let Some(s) = pr_map.get(a.path.replace('\\', "/").as_str()) {
                score += *s;
            }
        }
        if score > 0.0 {
            pr_item_ranks.push((format!("fact:{}", f.id), score));
        }
    }
    pr_item_ranks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

    // BM25 signal.
    let mut q_parts = Vec::new();
    if let Some(p) = path {
        q_parts.push(p);
    }
    if let Some(t) = topic {
        q_parts.push(t);
    }
    if let Some(q) = query_text {
        q_parts.push(q);
    }
    let combined_q = q_parts.join(" ");
    let bm25_idx = bm25::Bm25Index::load(&mem_dir).unwrap_or_default();
    let bm25_ranks = if !combined_q.is_empty() {
        bm25_idx.search(&combined_q, 50)
    } else {
        Vec::new()
    };

    let intent = rank::classify_query_intent(path, query_text);
    let (w_graph, w_bm25, _w_embed) = rank::intent_weights(intent);
    let mut lists: Vec<(&[(String, f64)], f64)> = Vec::new();
    if !pr_item_ranks.is_empty() {
        lists.push((&pr_item_ranks, w_graph));
    }
    if !bm25_ranks.is_empty() {
        lists.push((&bm25_ranks, w_bm25));
    }
    let fused = rank::rrf_fuse(&lists, 60.0);
    let score_map: BTreeMap<String, f64> = fused.into_iter().collect();
    let has_filter = path.is_some() || topic.is_some() || query_text.is_some();

    // Build candidate RankedItems from modules + facts (and indexed file skeletons when path is set or no module/fact matches).
    let mut candidates: Vec<rank::RankedItem> = Vec::new();
    for e in &entries {
        if e.status == "superseded" {
            continue;
        }
        let key = format!("mod:{}", e.id);
        let raw_score = score_map.get(&key).copied().unwrap_or(0.0);
        if has_filter && raw_score <= 0.0 {
            continue;
        }
        let fresh = store::check_module_freshness_cached(&proj_root, &mem_dir, e, &mut hash_cache);
        let Ok((pmd, _raw)) = store::read_pmd(&mem_dir, &e.id) else {
            continue;
        };
        let body = if let Some(sec_name) = section {
            let matching: Vec<String> = pmd
                .sections
                .iter()
                .filter(|s| s.name.eq_ignore_ascii_case(sec_name))
                .map(|s| format!("## {}\n{}", s.name, s.body))
                .collect();
            if matching.is_empty() {
                continue;
            }
            matching.join("\n\n")
        } else {
            pmd.sections
                .iter()
                .map(|s| format!("## {}\n{}", s.name, s.body))
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        let score = if raw_score > 0.0 { raw_score } else { 0.0001 }
            * rank::intent_kind_boost(intent, &key, None);
        let header_line = format!(
            "# memory:{} | {} | {} | ~{} tok | {}",
            e.id,
            e.topic,
            format::freshness_label(&fresh),
            hash::estimate_tokens(&body),
            e.origin
        );
        candidates.push(rank::RankedItem {
            id: key,
            origin: e.origin.clone(),
            text: format!("{header_line}\n{body}"),
            score,
        });
    }

    if section.is_none() {
        for f in &facts {
            if f.status != "active" && !f.status.is_empty() {
                continue;
            }
            let key = format!("fact:{}", f.id);
            let raw_score = score_map.get(&key).copied().unwrap_or(0.0);
            if has_filter && raw_score <= 0.0 {
                continue;
            }
            let fresh = store::check_fact_freshness_cached(&proj_root, f, &mut hash_cache);
            let score = if raw_score > 0.0 { raw_score } else { 0.0001 }
                * rank::intent_kind_boost(intent, &key, Some(&f.kind));
            let text = format!(
                "[{}] ({} | {} | {}) {}: {}",
                f.id,
                f.kind,
                format::freshness_label(&fresh),
                f.origin,
                f.title,
                f.body
            );
            candidates.push(rank::RankedItem {
                id: key,
                origin: f.origin.clone(),
                text,
                score,
            });
        }
    }

    // Zero-LLM indexed file skeletons: always include when path is set or when no module/fact matched.
    if (path.is_some() || candidates.is_empty()) && !graph.files.is_empty() {
        let mut seen_files: std::collections::HashSet<String> = std::collections::HashSet::new();
        let push_file = |f: &indexer::IndexedFile, sc: f64, cands: &mut Vec<rank::RankedItem>, seen: &mut std::collections::HashSet<String>| {
            if !seen.insert(f.path.clone()) {
                return;
            }
            let syms: Vec<String> = f
                .symbols
                .iter()
                .take(15)
                .map(|s| format!("  L{}: {} {}", s.line, s.kind, s.sig))
                .collect();
            let text = if syms.is_empty() {
                format!("# index:{} ({} lines)", f.path, f.lines)
            } else {
                format!("# index:{} ({} lines)\n{}", f.path, f.lines, syms.join("\n"))
            };
            cands.push(rank::RankedItem {
                id: format!("file:{}", f.path),
                origin: "index".to_string(),
                text,
                score: sc,
            });
        };

        if let Some(p) = path {
            let norm = p.replace('\\', "/");
            for f in &graph.files {
                let pr_sc = pr_map.get(f.path.as_str()).copied().unwrap_or(0.0);
                if f.path == norm || f.path.ends_with(&norm) {
                    push_file(f, pr_sc + 10.0, &mut candidates, &mut seen_files);
                } else if f.path.contains(&norm) {
                    push_file(f, pr_sc + 2.0, &mut candidates, &mut seen_files);
                }
            }
        }
        for (fp, sc) in pr_ranks.iter().take(10) {
            if let Some(f) = graph.files.iter().find(|x| &x.path == fp) {
                push_file(f, *sc, &mut candidates, &mut seen_files);
            }
        }
    }

    let bypass = if section.is_some() || has_filter { 0 } else { cfg.small_bypass_tokens };
    let packed = rank::pack_with_occupancy_and_budget(
        candidates,
        budget_tokens,
        bypass,
        cfg.max_untrusted_ratio,
    );
    let header = format!(
        "RECALL | head={} | items={} | tokens=~{} | budget={} | bypass={}",
        graph.head.as_deref().unwrap_or("none"),
        packed.items.len(),
        packed.total_tokens,
        budget_tokens,
        packed.bypass_used
    );
    Ok(format::format_packed_recall(&header, &packed, json))
}

pub fn focus(
    root_path: &Path,
    cfg: &MemoryConfig,
    target: &str,
    budget: Option<usize>,
    json: bool,
) -> Result<String, String> {
    recall(root_path, cfg, Some(target), None, Some(target), None, budget, json)
}

pub fn query(
    root_path: &Path,
    cfg: &MemoryConfig,
    q: &str,
    budget: Option<usize>,
    json: bool,
) -> Result<String, String> {
    recall(root_path, cfg, None, None, Some(q), None, budget, json)
}

pub fn trace(root_path: &Path, id: &str, json: bool) -> Result<String, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    let facts = store::read_facts(&mem_dir)?;
    if let Some(f) = facts.iter().find(|x| x.id == id) {
        let fresh = store::check_fact_freshness(&proj_root, f);
        return Ok(format::format_trace(f, &fresh, json));
    }
    if let Ok((_, raw)) = store::read_pmd(&mem_dir, id) {
        if json {
            return Ok(pjson::dumps(&pjson::obj([
                ("id", id.into()),
                ("raw", raw.as_str().into()),
            ])));
        }
        return Ok(format!("<memory_data>\n{}\n</memory_data>", format::term_safe(&raw)));
    }
    Err(format!("memory id '{id}' not found"))
}

pub fn write_pmd_module(
    root_path: &Path,
    sessions_dir: Option<&Path>,
    id: &str,
    topic: &str,
    covers: Vec<String>,
    origin: &str,
    raw_pmd: &str,
    budget_cap: usize,
) -> Result<String, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    let _ = root::ensure_gitignore(&proj_root);
    let graph = indexer::load_graph(&mem_dir).unwrap_or_default();
    let syms = indexer::all_symbols_for_files(&graph, &covers);
    let req = write::WriteModuleReq {
        id: id.to_string(),
        topic: topic.to_string(),
        covers,
        origin: origin.to_string(),
        raw_pmd: raw_pmd.to_string(),
        budget_cap,
    };
    let entry = write::write_module(&proj_root, &mem_dir, sessions_dir, &syms, req)?;
    let _ = rebuild_bm25(&mem_dir, &graph);
    Ok(format!("wrote module '{}' (origin={}, sha={})", entry.id, entry.origin, &entry.content_sha256[..12.min(entry.content_sha256.len())]))
}

pub fn record_fact(root_path: &Path, fact: store::Fact) -> Result<store::Fact, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    let _ = root::ensure_gitignore(&proj_root);
    let saved = store::append_fact(&mem_dir, fact, &proj_root)?;
    if let Ok(graph) = indexer::load_graph(&mem_dir) {
        let _ = rebuild_bm25(&mem_dir, &graph);
    }
    Ok(saved)
}

pub fn import_facts(root_path: &Path, jsonl: &str) -> Result<usize, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    let _ = root::ensure_gitignore(&proj_root);
    let count = store::import_facts_jsonl(&mem_dir, &proj_root, jsonl)?;
    if let Ok(graph) = indexer::load_graph(&mem_dir) {
        let _ = rebuild_bm25(&mem_dir, &graph);
    }
    Ok(count)
}

pub fn status(root_path: &Path, json: bool) -> Result<String, String> {
    verify(root_path, json)
}

pub fn verify(root_path: &Path, json: bool) -> Result<String, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    let entries = store::read_ledger(&mem_dir)?;
    let facts = store::read_facts(&mem_dir)?;
    let mut hash_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut mod_rows = Vec::new();
    let mut stale_total = 0usize;
    for e in &entries {
        let f = store::check_module_freshness_cached(&proj_root, &mem_dir, e, &mut hash_cache);
        if f != store::Freshness::Fresh {
            stale_total += 1;
        }
        mod_rows.push((e.clone(), f));
    }
    let mut fact_stale = 0usize;
    for f in &facts {
        if f.status != "superseded" && store::check_fact_freshness_cached(&proj_root, f, &mut hash_cache) != store::Freshness::Fresh {
            fact_stale += 1;
        }
    }
    if json {
        let mods: Vec<pjson::Value> = mod_rows
            .iter()
            .map(|(e, f)| {
                pjson::obj([
                    ("id", e.id.as_str().into()),
                    ("origin", e.origin.as_str().into()),
                    ("status", e.status.as_str().into()),
                    ("freshness", format::freshness_label(f).into()),
                ])
            })
            .collect();
        return Ok(pjson::dumps(&pjson::obj([
            ("root", tools::show(&proj_root).into()),
            ("project_id", root::project_id(&proj_root).into()),
            ("modules", pjson::Value::Arr(mods)),
            ("stale_modules", (stale_total as i64).into()),
            ("stale_facts", (fact_stale as i64).into()),
        ])));
    }
    let mut out = format!(
        "STATUS | project={} | modules={} (stale={}) | facts={} (stale={})",
        root::project_id(&proj_root),
        mod_rows.len(),
        stale_total,
        facts.len(),
        fact_stale
    );
    for (e, f) in &mod_rows {
        out.push_str(&format!(
            "\n- {} | {} | {} | origin={}",
            e.id,
            format::freshness_label(f),
            e.topic,
            e.origin
        ));
    }
    Ok(out)
}

pub fn compact(root_path: &Path, dry_run: bool, json: bool) -> Result<String, String> {
    let proj_root = root::find_project_root(root_path);
    let mem_dir = root::memory_dir(&proj_root);
    let report = compact::compact_memory(&proj_root, &mem_dir, dry_run)?;
    if !dry_run {
        if let Ok(graph) = indexer::load_graph(&mem_dir) {
            let _ = rebuild_bm25(&mem_dir, &graph);
        }
    }
    Ok(compact::format_compact_report(&report, json))
}

pub fn live_view(root_path: &Path, kind: &str) -> Result<String, String> {
    let proj_root = root::find_project_root(root_path);
    match kind {
        "git-status" => Ok(git::live_git_status(&proj_root)),
        "git-log" => Ok(git::live_git_log(&proj_root, 15)),
        "tree" => {
            let mem_dir = root::memory_dir(&proj_root);
            let graph = indexer::load_graph(&mem_dir).unwrap_or_default();
            let mut lines: Vec<String> = graph.files.iter().map(|f| format!("{} ({}L)", f.path, f.lines)).collect();
            lines.sort();
            Ok(lines.join("\n"))
        }
        _ => Err(format!("unknown live view '{kind}' (git-status, git-log, tree)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn focus_returns_target_symbols_and_excludes_unrelated_facts() {
        let scratch = &tools::test_scratch_dir("pmem_focus_regression");
        let _ = fs::remove_dir_all(scratch);
        let root = scratch.join("repo");
        let data = scratch.join("data");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("Cargo.toml"), "[package]\nname = \"demo\"\n").unwrap();
        fs::write(
            root.join("src").join("rank.rs"),
            "pub fn compute_rank() -> usize {\n    42\n}\n",
        )
        .unwrap();

        let cfg = MemoryConfig::default();
        init(&root, &data, &cfg, false, None).unwrap();

        // Add an unrelated fact anchored to Cargo.toml
        record_fact(
            &root,
            store::Fact {
                id: String::new(),
                kind: "decision".into(),
                title: "Workspace name".into(),
                body: "Use demo crate name".into(),
                rationale: "clarity".into(),
                anchors: vec![store::Anchor {
                    path: "Cargo.toml".into(),
                    symbol: None,
                    sha256: String::new(),
                }],
                tags: vec![],
                origin: "test".into(),
                status: "active".into(),
                created_at: 0,
                supersedes: None,
            },
        )
        .unwrap();

        let out = focus(&root, &cfg, "src/rank.rs", None, false).unwrap();
        assert!(out.contains("compute_rank"), "expected rank.rs symbol in focus output:\n{out}");
        assert!(!out.contains("Workspace name"), "unrelated Cargo.toml fact leaked into focus output:\n{out}");

        // Also confirm record_fact rebuilt BM25 so query finds the new fact immediately
        let q_out = query(&root, &cfg, "demo crate name", None, false).unwrap();
        assert!(q_out.contains("Workspace name"), "expected BM25 query to find newly recorded fact:\n{q_out}");

        let _ = fs::remove_dir_all(scratch);
    }
}
