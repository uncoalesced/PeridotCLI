// Engineered by uncoalesced
//! `format`: Wire formatting, text safety, freshness labeling, and rendering for memory and recall.

use std::collections::BTreeMap;
use crate::store::{Freshness, LedgerEntry, Fact};

/// Replaces control characters (except `\n` and `\t`) with `?`.
pub fn term_safe(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\n' || c == '\t' || (!c.is_control() && (c as u32) >= 32) {
                c
            } else {
                '?'
            }
        })
        .collect()
}

/// Formats Freshness enum into standard label strings.
pub fn freshness_label(f: &Freshness) -> String {
    match f {
        Freshness::Fresh => "FRESH".to_string(),
        Freshness::Stale(n) => format!("STALE({})", n),
        Freshness::Missing(n) => format!("MISSING({})", n),
        Freshness::Unverified => "UNVERIFIED".to_string(),
    }
}

/// Formats Tier 0 router memory view.
pub fn format_tier0_router(
    head: Option<&str>,
    entries: &[(LedgerEntry, Freshness, usize)],
    invariants: &[Fact],
    gotchas: &[Fact],
    json: bool,
) -> String {
    if json {
        let mut map = BTreeMap::new();
        map.insert("head".to_string(), pjson::Value::Str(head.unwrap_or("none").to_string()));
        let mut mod_list = Vec::new();
        let mut stale_count = 0;
        for (entry, freshness, _tok) in entries {
            let mut m = BTreeMap::new();
            m.insert("id".to_string(), pjson::Value::Str(entry.id.clone()));
            m.insert("topic".to_string(), pjson::Value::Str(entry.topic.clone()));
            m.insert("freshness".to_string(), pjson::Value::Str(freshness_label(freshness)));
            if !matches!(freshness, Freshness::Fresh) {
                stale_count += 1;
            }
            mod_list.push(pjson::Value::Obj(m));
        }
        map.insert("modules".to_string(), pjson::Value::Arr(mod_list));
        map.insert("stale".to_string(), pjson::Value::Float(stale_count as f64));
        map.insert("facts".to_string(), pjson::Value::Float((invariants.len() + gotchas.len()) as f64));
        return pjson::dumps(&pjson::Value::Obj(map));
    }

    let head_str = head.unwrap_or("none");
    let modules_n = entries.len();
    let mut stale_s = 0;
    for (_, f, _) in entries {
        if !matches!(f, Freshness::Fresh) {
            stale_s += 1;
        }
    }
    let facts_f = invariants.len() + gotchas.len();

    let mut out = String::new();
    out.push_str(&format!("MEM v1 | head={} | modules={} | stale={} | facts={}\n", head_str, modules_n, stale_s, facts_f));

    if !invariants.is_empty() {
        out.push_str("\nINVARIANTS:\n");
        for inv in invariants {
            out.push_str(&format!("- [{}] {}\n", inv.id, term_safe(&inv.title)));
        }
    }

    if !entries.is_empty() {
        out.push_str("\nMODULE ROUTER:\n");
        for (entry, freshness, tok) in entries {
            out.push_str(&format!(
                "- {} | {} | {} | ~{} tok | {}\n",
                entry.id,
                term_safe(&entry.topic),
                freshness_label(freshness),
                tok,
                entry.origin
            ));
        }
    }

    if !gotchas.is_empty() {
        out.push_str("\nGOTCHAS:\n");
        for g in gotchas {
            out.push_str(&format!("- [{}] {}\n", g.id, term_safe(&g.title)));
        }
    }

    out.push_str("\nNEXT: peridot memory focus <path|symbol> | peridot memory query \"<text>\" | peridot memory trace <id>");

    format!("<memory_data>\n{}\n</memory_data>", out)
}

/// Formats packed recall results.
pub fn format_packed_recall(header: &str, packed: &crate::rank::PackedResult, json: bool) -> String {
    if json {
        let mut map = BTreeMap::new();
        map.insert("header".to_string(), pjson::Value::Str(header.to_string()));
        map.insert("total_tokens".to_string(), pjson::Value::Float(packed.total_tokens as f64));
        map.insert("truncated_count".to_string(), pjson::Value::Float(packed.truncated_count as f64));
        map.insert("bypass_used".to_string(), pjson::Value::Bool(packed.bypass_used));
        let items_val: Vec<pjson::Value> = packed.items.iter().map(|item| {
            let mut m = BTreeMap::new();
            m.insert("id".to_string(), pjson::Value::Str(item.id.clone()));
            m.insert("origin".to_string(), pjson::Value::Str(item.origin.clone()));
            m.insert("score".to_string(), pjson::Value::Float(item.score));
            m.insert("text".to_string(), pjson::Value::Str(item.text.clone()));
            pjson::Value::Obj(m)
        }).collect();
        map.insert("items".to_string(), pjson::Value::Arr(items_val));
        return pjson::dumps(&pjson::Value::Obj(map));
    }

    let mut out = String::new();
    out.push_str(header);
    out.push('\n');
    for item in &packed.items {
        out.push_str(&format!("--- id: {} (origin: {}, score: {:.3})\n{}\n", item.id, item.origin, item.score, term_safe(&item.text)));
    }

    if packed.truncated_count > 0 {
        out.push_str(&format!("\n[TRUNCATED: +{} more items; narrow with --section X or raise --budget]", packed.truncated_count));
    }

    format!("<memory_data>\n{}\n</memory_data>", out)
}

/// Formats a full detail Tier 2 trace for a fact.
pub fn format_trace(fact: &Fact, freshness: &Freshness, json: bool) -> String {
    let anchors_json: Vec<pjson::Value> = fact
        .anchors
        .iter()
        .map(|a| {
            let prefix: String = a.sha256.chars().take(12).collect();
            pjson::obj([
                ("path", a.path.as_str().into()),
                (
                    "symbol",
                    a.symbol
                        .as_deref()
                        .map(pjson::Value::from)
                        .unwrap_or(pjson::Value::Null),
                ),
                ("sha256", a.sha256.as_str().into()),
                ("sha256_prefix", prefix.as_str().into()),
            ])
        })
        .collect();
    if json {
        let mut m = BTreeMap::new();
        m.insert("id".to_string(), pjson::Value::Str(fact.id.clone()));
        m.insert("kind".to_string(), pjson::Value::Str(fact.kind.clone()));
        m.insert("status".to_string(), pjson::Value::Str(fact.status.clone()));
        m.insert("certainty".to_string(), pjson::Value::Str(fact.certainty.clone()));
        m.insert(
            "verified_commit".to_string(),
            fact.verified_commit
                .as_deref()
                .map(pjson::Value::from)
                .unwrap_or(pjson::Value::Null),
        );
        m.insert("created_at".to_string(), pjson::Value::Int(fact.created_at as i64));
        m.insert("freshness".to_string(), pjson::Value::Str(freshness_label(freshness)));
        m.insert("origin".to_string(), pjson::Value::Str(fact.origin.clone()));
        m.insert("anchors".to_string(), pjson::Value::Arr(anchors_json));
        m.insert("title".to_string(), pjson::Value::Str(fact.title.clone()));
        m.insert("body".to_string(), pjson::Value::Str(fact.body.clone()));
        m.insert("rationale".to_string(), pjson::Value::Str(fact.rationale.clone()));
        m.insert(
            "supersedes".to_string(),
            fact.supersedes
                .as_deref()
                .map(pjson::Value::from)
                .unwrap_or(pjson::Value::Null),
        );
        return pjson::dumps(&pjson::Value::Obj(m));
    }

    let mut out = String::new();
    out.push_str(&format!("TRACE: {}\n", fact.id));
    out.push_str(&format!(
        "Kind: {} | Certainty: {} | Status: {} | Freshness: {} | Origin: {}\n",
        fact.kind,
        fact.certainty,
        fact.status,
        freshness_label(freshness),
        fact.origin
    ));
    out.push_str(&format!(
        "Commit: {} | Created-At: {}\n",
        fact.verified_commit.as_deref().unwrap_or("none"),
        fact.created_at
    ));
    if !fact.anchors.is_empty() {
        out.push_str("Anchors:\n");
        for a in &fact.anchors {
            let sym = a.symbol.as_deref().map(|s| format!("::{s}")).unwrap_or_default();
            let sha_p: String = a.sha256.chars().take(12).collect();
            let sha_s = if sha_p.is_empty() { "none" } else { sha_p.as_str() };
            out.push_str(&format!("  - {}{} (sha256:{})\n", term_safe(&a.path), term_safe(&sym), sha_s));
        }
    }
    out.push_str(&format!("Title: {}\n\n", term_safe(&fact.title)));
    out.push_str("Body:\n");
    out.push_str(&term_safe(&fact.body));
    if !fact.rationale.is_empty() {
        out.push_str("\n\nRationale:\n");
        out.push_str(&term_safe(&fact.rationale));
    }
    if let Some(ref sup) = fact.supersedes {
        out.push_str(&format!("\n\nSupersedes: {}", sup));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_term_safe() {
        let dirty = "hello\x01world\nnewline\ttab";
        let clean = term_safe(dirty);
        assert_eq!(clean, "hello?world\nnewline\ttab");
    }

    #[test]
    fn test_freshness_label() {
        assert_eq!(freshness_label(&Freshness::Fresh), "FRESH");
        assert_eq!(freshness_label(&Freshness::Stale(2)), "STALE(2)");
        assert_eq!(freshness_label(&Freshness::Missing(1)), "MISSING(1)");
        assert_eq!(freshness_label(&Freshness::Unverified), "UNVERIFIED");
    }

    #[test]
    fn test_format_tier0_router_and_truncated() {
        let entry = LedgerEntry {
            id: "core".to_string(),
            topic: "Core engine".to_string(),
            covers: vec![],
            origin: "test".to_string(),
            status: "active".to_string(),
            updated_at: 0,
            content_sha256: "".to_string(),
            verified_commit: None,
        };
        let router = format_tier0_router(Some("abc1234"), &[(entry, Freshness::Fresh, 120)], &[], &[], false);
        assert!(router.contains("<memory_data>"));
        assert!(router.contains("MEM v1 | head=abc1234"));

        let packed = crate::rank::PackedResult {
            items: vec![],
            total_tokens: 10,
            truncated_count: 5,
            bypass_used: false,
            untrusted_tokens: 0,
        };
        let recall = format_packed_recall("Header", &packed, false);
        assert!(recall.contains("[TRUNCATED: +5 more items; narrow with --section X or raise --budget]"));
    }
}
