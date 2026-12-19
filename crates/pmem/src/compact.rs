// Engineered by uncoalesced
use std::path::Path;

use crate::indexer::{load_graph, save_graph};
use crate::store::{
    append_history, check_fact_freshness, check_module_freshness, now_secs, read_facts, read_ledger, write_facts,
    Freshness, HistoryEvent,
};

#[derive(Debug, Clone, Default)]
pub struct CompactReport {
    pub dry_run: bool,
    pub deduplicated_facts: usize,
    pub missing_facts_archived: usize,
    pub stale_modules_flagged: usize,
    pub pruned_weak_edges: usize,
}

pub fn compact_memory(root: &Path, mem_dir: &Path, dry_run: bool) -> Result<CompactReport, String> {
    let mut report = CompactReport {
        dry_run,
        ..Default::default()
    };

    // 1. Facts compaction (Deduplication + Missing-anchor archival)
    let mut facts = read_facts(mem_dir)?;
    let mut facts_changed = false;
    let mut history_events = Vec::new();
    let ts = now_secs();
    let commit = crate::git::head_short(root);

    // Deduplication (never delete!)
    // Normalizes (kind, title.to_ascii_lowercase().trim(), body.to_ascii_lowercase().trim()) for active facts.
    // If a duplicate is found later in the list, mark the older one status = "superseded" and increment deduplicated_facts.
    // Wait, let's trace carefully: "If a duplicate is found later in the list, mark the older one `status = "superseded"`"
    // Usually, if we encounter a duplicate, which one is older? If we iterate from start to end, the earlier one is older.
    // Wait, let's re-read: "If a duplicate is found later in the list, mark the older one `status = "superseded"`"
    // That means if fact[j] is identical to fact[i] (where i < j), fact[i] is older, so fact[i].status = "superseded".
    let len = facts.len();
    for i in 0..len {
        if facts[i].status != "active" {
            continue;
        }
        let k_i = facts[i].kind.trim().to_ascii_lowercase();
        let t_i = facts[i].title.trim().to_ascii_lowercase();
        let b_i = facts[i].body.trim().to_ascii_lowercase();

        for j in (i + 1)..len {
            if facts[j].status != "active" {
                continue;
            }
            let k_j = facts[j].kind.trim().to_ascii_lowercase();
            let t_j = facts[j].title.trim().to_ascii_lowercase();
            let b_j = facts[j].body.trim().to_ascii_lowercase();

            if k_i == k_j && t_i == t_j && b_i == b_j {
                // fact[i] is older than fact[j]
                let prev = facts[i].status.clone();
                facts[i].status = "superseded".to_string();
                report.deduplicated_facts += 1;
                facts_changed = true;
                history_events.push(HistoryEvent {
                    ts,
                    target_id: facts[i].id.clone(),
                    action: "compact_supersede".into(),
                    origin: "compact".into(),
                    commit: commit.clone(),
                    prev_status: Some(prev),
                    new_status: Some("superseded".into()),
                    reason: format!("duplicate of {}", facts[j].id),
                });
                break; // fact[i] is now superseded, stop comparing it
            }
        }
    }

    // Missing-anchor archival (never delete!):
    // For remaining active facts with non-empty `anchors`, if `check_fact_freshness(root, f)` is `Freshness::Missing(_)`,
    // mark `status = "archived_missing"` and increment `missing_facts_archived`.
    for f in &mut facts {
        if f.status != "active" {
            continue;
        }
        if !f.anchors.is_empty() {
            if let Freshness::Missing(_) = check_fact_freshness(root, f) {
                let prev = f.status.clone();
                f.status = "archived_missing".to_string();
                report.missing_facts_archived += 1;
                facts_changed = true;
                history_events.push(HistoryEvent {
                    ts,
                    target_id: f.id.clone(),
                    action: "compact_archive_missing".into(),
                    origin: "compact".into(),
                    commit: commit.clone(),
                    prev_status: Some(prev),
                    new_status: Some("archived_missing".into()),
                    reason: "missing anchor path".into(),
                });
            }
        }
    }

    if !dry_run && facts_changed {
        write_facts(mem_dir, &facts)?;
        for ev in history_events {
            let _ = append_history(mem_dir, &ev);
        }
    }

    // 2. Module freshness audit
    // Loads ledger via `read_ledger(mem_dir)?`; counts active modules whose `check_module_freshness` is not `Freshness::Fresh` into `stale_modules_flagged`.
    if let Ok(ledger) = read_ledger(mem_dir) {
        for entry in ledger {
            if entry.status == "superseded" {
                continue;
            }
            let freshness = check_module_freshness(root, mem_dir, &entry);
            if freshness != Freshness::Fresh {
                report.stale_modules_flagged += 1;
            }
        }
    }

    // 3. Graph noise pruning
    // Loads `index/graph.json` (if present); removes `cochange` edges with `weight < 0.15` (counting into `pruned_weak_edges`),
    // and saves via `save_graph` if `!dry_run && pruned_weak_edges > 0`.
    if let Ok(mut graph) = load_graph(mem_dir) {
        let initial_edge_count = graph.edges.len();
        graph.edges.retain(|e| {
            if e.kind == "cochange" && e.weight < 0.15 {
                false
            } else {
                true
            }
        });
        let pruned = initial_edge_count - graph.edges.len();
        if pruned > 0 {
            report.pruned_weak_edges = pruned;
            if !dry_run {
                save_graph(mem_dir, &graph)?;
            }
        }
    }

    Ok(report)
}

pub fn format_compact_report(r: &CompactReport, json: bool) -> String {
    if json {
        let val = pjson::obj([
            ("dry_run", r.dry_run.into()),
            ("deduplicated_facts", (r.deduplicated_facts as i64).into()),
            ("missing_facts_archived", (r.missing_facts_archived as i64).into()),
            ("stale_modules_flagged", (r.stale_modules_flagged as i64).into()),
            ("pruned_weak_edges", (r.pruned_weak_edges as i64).into()),
        ]);
        pjson::dumps(&val)
    } else {
        format!(
            "compact (dry_run={}): deduplicated_facts={}, missing_facts_archived={}, stale_modules_flagged={}, pruned_weak_edges={}",
            r.dry_run, r.deduplicated_facts, r.missing_facts_archived, r.stale_modules_flagged, r.pruned_weak_edges
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use crate::store::{Fact, Anchor, write_facts};
    use crate::indexer::{GraphData, GraphEdge, save_graph};

    #[test]
    fn test_compact_workflow() {
        let pid = std::process::id();
        let test_dir = tools::test_scratch_dir(&format!("pmem_compact_test_{pid}"));
        let _ = fs::remove_dir_all(&test_dir);
        let _ = fs::create_dir_all(&test_dir);

        let root_dir = test_dir.join("root");
        let mem_dir = test_dir.join(".peridot");
        let _ = fs::create_dir_all(&root_dir);
        let _ = fs::create_dir_all(&mem_dir.join("index"));

        // 1. Setup facts: two identical active facts (should deduplicate older to superseded), one fact with a missing anchor (should archive_missing)
        let f1 = Fact {
            id: "F001".to_string(),
            kind: "design".to_string(),
            title: "  Duplicate Title ".to_string(),
            body: "Same Body content".to_string(),
            rationale: "".to_string(),
            anchors: vec![],
            tags: vec![],
            origin: "test".to_string(),
            status: "active".to_string(),
            created_at: 100,
            supersedes: None,
            certainty: "verified".to_string(),
            verified_commit: None,
        };
        let f2 = Fact {
            id: "F002".to_string(),
            kind: "design".to_string(),
            title: "duplicate title".to_string(),
            body: "same body content".to_string(),
            rationale: "".to_string(),
            anchors: vec![],
            tags: vec![],
            origin: "test".to_string(),
            status: "active".to_string(),
            created_at: 200,
            supersedes: None,
            certainty: "verified".to_string(),
            verified_commit: None,
        };
        let f3 = Fact {
            id: "F003".to_string(),
            kind: "bug".to_string(),
            title: "Missing anchor fact".to_string(),
            body: "Anchored to non-existent file".to_string(),
            rationale: "".to_string(),
            anchors: vec![Anchor {
                path: "nonexistent.rs".to_string(),
                symbol: None,
                sha256: "abc".to_string(),
            }],
            tags: vec![],
            origin: "test".to_string(),
            status: "active".to_string(),
            created_at: 300,
            supersedes: None,
            certainty: "inferred".to_string(),
            verified_commit: None,
        };

        write_facts(&mem_dir, &[f1, f2, f3]).unwrap();

        // 2. Setup graph with weak cochange edge (< 0.15)
        let graph = GraphData {
            edges: vec![
                GraphEdge {
                    from: "a.rs".to_string(),
                    to: "b.rs".to_string(),
                    kind: "cochange".to_string(),
                    confidence: "low".to_string(),
                    weight: 0.10,
                },
                GraphEdge {
                    from: "b.rs".to_string(),
                    to: "c.rs".to_string(),
                    kind: "cochange".to_string(),
                    confidence: "high".to_string(),
                    weight: 0.25,
                },
            ],
            ..Default::default()
        };
        save_graph(&mem_dir, &graph).unwrap();

        // 3. Test dry_run = true
        let report_dry = compact_memory(&root_dir, &mem_dir, true).unwrap();
        assert_eq!(report_dry.dry_run, true);
        assert_eq!(report_dry.deduplicated_facts, 1);
        assert_eq!(report_dry.missing_facts_archived, 1);
        assert_eq!(report_dry.pruned_weak_edges, 1);

        // Verify disk was NOT changed during dry_run
        let facts_after_dry = read_facts(&mem_dir).unwrap();
        assert_eq!(facts_after_dry[0].status, "active"); // F001 still active

        // 4. Test real run (dry_run = false)
        let report_real = compact_memory(&root_dir, &mem_dir, false).unwrap();
        assert_eq!(report_real.dry_run, false);
        assert_eq!(report_real.deduplicated_facts, 1);
        assert_eq!(report_real.missing_facts_archived, 1);
        assert_eq!(report_real.pruned_weak_edges, 1);

        // Verify disk changes: F001 superseded, F003 archived_missing, both rows kept (never deleted)
        let facts_after_real = read_facts(&mem_dir).unwrap();
        assert_eq!(facts_after_real.len(), 3);
        assert_eq!(facts_after_real[0].id, "F001");
        assert_eq!(facts_after_real[0].status, "superseded");
        assert_eq!(facts_after_real[1].id, "F002");
        assert_eq!(facts_after_real[1].status, "active");
        assert_eq!(facts_after_real[2].id, "F003");
        assert_eq!(facts_after_real[2].status, "archived_missing");

        // Verify report formatting
        let formatted_txt = format_compact_report(&report_real, false);
        assert!(formatted_txt.contains("deduplicated_facts=1"));

        let formatted_json = format_compact_report(&report_real, true);
        assert!(formatted_json.contains("deduplicated_facts"));

        let _ = fs::remove_dir_all(&test_dir);
    }
}
