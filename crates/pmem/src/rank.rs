// Engineered by uncoalesced
//! `rank`: Personalized PageRank, Reciprocal Rank Fusion, and budget packing.

use crate::indexer::GraphData;
use std::collections::HashMap;

/// Runs Personalized PageRank over graph files (nodes) and directed weighted edges.
/// `cochange` edges are treated as bidirectional.
/// Restart vector concentrated on `seeds` (if empty, uniform over all nodes).
pub fn personalized_pagerank(
    graph: &GraphData,
    seeds: &[String],
    damping: f64,
    iters: usize,
) -> Vec<(String, f64)> {
    let nodes: Vec<String> = graph.files.iter().map(|f| f.path.clone()).collect();
    if nodes.is_empty() {
        return Vec::new();
    }

    let n = nodes.len();
    let node_to_idx: HashMap<&str, usize> = nodes
        .iter()
        .enumerate()
        .map(|(idx, path)| (path.as_str(), idx))
        .collect();

    let mut out_weights = vec![0.0; n];
    let mut outgoing: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];

    let mut add_edge = |u: usize, v: usize, w: f64| {
        outgoing[u].push((v, w));
        out_weights[u] += w;
    };

    for edge in &graph.edges {
        if let (Some(&u), Some(&v)) = (node_to_idx.get(edge.from.as_str()), node_to_idx.get(edge.to.as_str())) {
            let w = if edge.weight <= 0.0 { 1.0 } else { edge.weight };
            add_edge(u, v, w);
            if edge.kind == "cochange" {
                add_edge(v, u, w);
            }
        }
    }

    let mut v_vec = vec![0.0; n];
    let valid_seeds: Vec<usize> = seeds
        .iter()
        .filter_map(|s| node_to_idx.get(s.as_str()).copied())
        .collect();

    if valid_seeds.is_empty() {
        let uniform = 1.0 / (n as f64);
        for val in v_vec.iter_mut() {
            *val = uniform;
        }
    } else {
        let weight_per_seed = 1.0 / (valid_seeds.len() as f64);
        for &idx in &valid_seeds {
            v_vec[idx] = weight_per_seed;
        }
    }

    let mut ranks = v_vec.clone();
    let d = if damping <= 0.0 || damping >= 1.0 { 0.85 } else { damping };
    let iterations = if iters == 0 { 30 } else { iters };

    for _ in 0..iterations {
        let mut r_new = vec![0.0; n];
        let mut dangling_sum = 0.0;
        for i in 0..n {
            if out_weights[i] == 0.0 {
                dangling_sum += ranks[i];
            } else {
                let ow = out_weights[i];
                for &(j, w) in &outgoing[i] {
                    r_new[j] += d * ranks[i] * (w / ow);
                }
            }
        }

        for j in 0..n {
            r_new[j] += d * dangling_sum * v_vec[j] + (1.0 - d) * v_vec[j];
        }

        ranks = r_new;
    }

    let mut results: Vec<(String, f64)> = nodes.into_iter().zip(ranks.into_iter()).collect();
    results.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    results
}

/// Standard Reciprocal Rank Fusion: score(id) += weight / (k + (rank + 1) as f64) with k = 60.0.
pub fn rrf_fuse(lists: &[(&[(String, f64)], f64)], k: f64) -> Vec<(String, f64)> {
    let k_val = if k <= 0.0 { 60.0 } else { k };
    let mut scores: HashMap<String, f64> = HashMap::new();

    for (list, weight) in lists {
        for (rank, (id, _score)) in list.iter().enumerate() {
            let r_f64 = (rank + 1) as f64;
            let increment = weight / (k_val + r_f64);
            *scores.entry(id.clone()).or_insert(0.0) += increment;
        }
    }

    let mut results: Vec<(String, f64)> = scores.into_iter().collect();
    results.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    results
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryIntent {
    SymbolOrPath,
    DecisionWhy,
    Broad,
}

pub fn classify_query_intent(path: Option<&str>, query: Option<&str>) -> QueryIntent {
    if path.is_some() {
        return QueryIntent::SymbolOrPath;
    }
    if let Some(q) = query {
        let q_lower = q.to_lowercase();
        let decision_keywords = [
            "why", "decision", "chose", "rejected", "session", "gotcha", "invariant", "rule", "bug", "trap", "reason"
        ];
        if decision_keywords.iter().any(|&kw| q_lower.contains(kw)) {
            return QueryIntent::DecisionWhy;
        }
        if q.contains('/') || q.contains('\\') || q.contains("::") || q.contains(".rs") || q.contains(".py") || q.contains(".ts") || q.contains(".js") || q.contains(".go") || q.contains(".toml") || q.contains(".md") || q.contains('_') {
            return QueryIntent::SymbolOrPath;
        }
        // check for internal uppercase char (camelCase like checkSecret)
        let chars: Vec<char> = q.chars().collect();
        let mut has_internal_upper = false;
        for i in 1..chars.len() {
            if chars[i].is_uppercase() && chars[i - 1].is_lowercase() {
                has_internal_upper = true;
                break;
            }
        }
        if has_internal_upper {
            return QueryIntent::SymbolOrPath;
        }
    }
    QueryIntent::Broad
}

pub fn intent_weights(intent: QueryIntent) -> (f64, f64, f64) {
    match intent {
        QueryIntent::SymbolOrPath => (1.5, 1.2, 0.6),
        QueryIntent::DecisionWhy => (0.6, 1.1, 1.6),
        QueryIntent::Broad => (1.0, 1.0, 1.0),
    }
}

pub fn intent_kind_boost(intent: QueryIntent, item_id: &str, fact_kind: Option<&str>) -> f64 {
    match intent {
        QueryIntent::DecisionWhy => {
            if item_id == "mod:sessions" || matches!(fact_kind, Some("decision" | "invariant" | "gotcha")) {
                1.35
            } else {
                1.0
            }
        }
        QueryIntent::SymbolOrPath => {
            if item_id.starts_with("mod:") || item_id.starts_with("file:") {
                1.2
            } else {
                1.0
            }
        }
        QueryIntent::Broad => 1.0,
    }
}

#[derive(Debug, Clone)]
pub struct RankedItem {
    pub id: String,
    pub origin: String,
    pub text: String,
    pub score: f64,
}

#[derive(Debug, Clone)]
pub struct PackedResult {
    pub items: Vec<RankedItem>,
    pub total_tokens: usize,
    pub truncated_count: usize,
    pub bypass_used: bool,
    pub untrusted_tokens: usize,
}

pub fn is_untrusted(origin: &str) -> bool {
    origin.starts_with("parent:") || origin == "untrusted" || origin.starts_with("web:")
}

pub fn pack_with_occupancy_and_budget(
    mut items: Vec<RankedItem>,
    budget_tokens: usize,
    small_bypass_tokens: usize,
    max_untrusted_ratio: f64,
) -> PackedResult {
    items.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));

    let ratio = if max_untrusted_ratio <= 0.0 { 0.25 } else { max_untrusted_ratio };
    let untrusted_budget = ((budget_tokens as f64) * ratio).floor() as usize;

    let mut all_tokens = 0;
    let mut untrusted_tokens_all = 0;

    for item in &items {
        let tok = crate::hash::estimate_tokens(&item.text);
        all_tokens += tok;
        if is_untrusted(&item.origin) {
            untrusted_tokens_all += tok;
        }
    }

    if small_bypass_tokens > 0 && all_tokens <= small_bypass_tokens {
        if untrusted_tokens_all <= untrusted_budget {
            return PackedResult {
                items,
                total_tokens: all_tokens,
                truncated_count: 0,
                bypass_used: true,
                untrusted_tokens: untrusted_tokens_all,
            };
        }
    }

    let mut packed_items = Vec::new();
    let mut total_tokens = 0;
    let mut untrusted_tokens = 0;
    let mut truncated_count = 0;

    for item in items {
        let tok = crate::hash::estimate_tokens(&item.text);
        let untrusted = is_untrusted(&item.origin);

        if total_tokens + tok > budget_tokens {
            truncated_count += 1;
            continue;
        }

        if untrusted {
            if untrusted_tokens + tok > untrusted_budget {
                truncated_count += 1;
                continue;
            }
            untrusted_tokens += tok;
        }

        total_tokens += tok;
        packed_items.push(item);
    }

    PackedResult {
        items: packed_items,
        total_tokens,
        truncated_count,
        bypass_used: false,
        untrusted_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_personalized_pagerank() {
        use crate::indexer::{GraphEdge, IndexedFile};
        let mut graph = GraphData::default();
        for p in ["a.rs", "b.rs", "c.rs"] {
            graph.files.push(IndexedFile {
                path: p.to_string(),
                lang: "rust".to_string(),
                sha256: String::new(),
                lines: 10,
                symbols: Vec::new(),
                imports: Vec::new(),
            });
        }

        graph.edges.push(GraphEdge {
            from: "a.rs".to_string(),
            to: "b.rs".to_string(),
            kind: "imports".to_string(),
            confidence: "EXTRACTED".to_string(),
            weight: 1.0,
        });
        graph.edges.push(GraphEdge {
            from: "b.rs".to_string(),
            to: "c.rs".to_string(),
            kind: "imports".to_string(),
            confidence: "EXTRACTED".to_string(),
            weight: 1.0,
        });

        let ranks = personalized_pagerank(&graph, &["a.rs".to_string()], 0.85, 30);
        assert!(!ranks.is_empty());
        assert!(ranks[0].0 == "a.rs" || ranks[0].0 == "b.rs");
    }

    #[test]
    fn test_rrf_fuse() {
        let list1 = vec![("a".to_string(), 1.0), ("b".to_string(), 0.5)];
        let list2 = vec![("b".to_string(), 1.0), ("c".to_string(), 0.5)];
        let fused = rrf_fuse(&[(&list1, 1.0), (&list2, 1.0)], 60.0);
        assert!(!fused.is_empty());
        assert_eq!(fused[0].0, "b");
    }

    #[test]
    fn test_small_bypass_and_occupancy() {
        let items = vec![
            RankedItem { id: "1".to_string(), origin: "trusted".to_string(), text: "hello".to_string(), score: 10.0 },
            RankedItem { id: "2".to_string(), origin: "parent:claude".to_string(), text: "world".to_string(), score: 9.0 },
        ];
        let res = pack_with_occupancy_and_budget(items.clone(), 100, 50, 0.25);
        assert!(res.bypass_used);

        let items2 = vec![
            RankedItem { id: "t".to_string(), origin: "trusted".to_string(), text: "0123456789".to_string(), score: 10.0 },
            RankedItem { id: "u".to_string(), origin: "parent:claude".to_string(), text: "012345678901234567890123456789".to_string(), score: 9.0 },
        ];
        let res2 = pack_with_occupancy_and_budget(items2, 20, 0, 0.25);
        assert_eq!(res2.truncated_count, 1);
        assert_eq!(res2.items.len(), 1);
        assert_eq!(res2.items[0].id, "t");
    }

    #[test]
    fn test_classify_query_intent() {
        assert_eq!(classify_query_intent(Some("foo.rs"), None), QueryIntent::SymbolOrPath);
        assert_eq!(classify_query_intent(None, Some("why did we do this")), QueryIntent::DecisionWhy);
        assert_eq!(classify_query_intent(None, Some("checkSecret")), QueryIntent::SymbolOrPath);
        assert_eq!(classify_query_intent(None, Some("some_func")), QueryIntent::SymbolOrPath);
        assert_eq!(classify_query_intent(None, Some("hello world")), QueryIntent::Broad);
    }

    #[test]
    fn test_intent_weights() {
        assert_eq!(intent_weights(QueryIntent::SymbolOrPath), (1.5, 1.2, 0.6));
        assert_eq!(intent_weights(QueryIntent::DecisionWhy), (0.6, 1.1, 1.6));
        assert_eq!(intent_weights(QueryIntent::Broad), (1.0, 1.0, 1.0));
    }

    #[test]
    fn test_intent_kind_boost() {
        assert_eq!(intent_kind_boost(QueryIntent::DecisionWhy, "mod:sessions", None), 1.35);
        assert_eq!(intent_kind_boost(QueryIntent::DecisionWhy, "other", Some("decision")), 1.35);
        assert_eq!(intent_kind_boost(QueryIntent::DecisionWhy, "other", Some("fact")), 1.0);

        assert_eq!(intent_kind_boost(QueryIntent::SymbolOrPath, "file:src/main.rs", None), 1.2);
        assert_eq!(intent_kind_boost(QueryIntent::SymbolOrPath, "other", None), 1.0);

        assert_eq!(intent_kind_boost(QueryIntent::Broad, "mod:sessions", Some("decision")), 1.0);
    }
}
