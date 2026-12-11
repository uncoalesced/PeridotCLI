// Engineered by uncoalesced

use std::collections::BTreeMap;
use std::path::Path;

pub fn tokenize(text: &str) -> Vec<String> {
    let mut raw_tokens = Vec::new();
    let mut current = String::new();

    for c in text.chars() {
        if c.is_alphanumeric() {
            current.push(c);
        } else {
            if !current.is_empty() {
                raw_tokens.push(current);
                current = String::new();
            }
        }
    }
    if !current.is_empty() {
        raw_tokens.push(current);
    }

    let mut result = Vec::new();
    for token in raw_tokens {
        if token.len() < 2 {
            continue;
        }
        let lower = token.to_lowercase();
        result.push(lower.clone());

        // Split snake_case
        if token.contains('_') {
            for part in token.split('_') {
                if part.len() >= 2 {
                    result.push(part.to_lowercase());
                }
            }
        }

        // Split camelCase / PascalCase boundaries
        let mut camel_parts = Vec::new();
        let mut cur_part = String::new();
        let chars: Vec<char> = token.chars().collect();
        for i in 0..chars.len() {
            let c = chars[i];
            if i > 0 && c.is_uppercase() {
                let prev = chars[i - 1];
                let next_lower = i + 1 < chars.len() && chars[i + 1].is_lowercase();
                if prev.is_lowercase() || next_lower {
                    if !cur_part.is_empty() {
                        camel_parts.push(cur_part);
                        cur_part = String::new();
                    }
                }
            }
            cur_part.push(c);
        }
        if !cur_part.is_empty() {
            camel_parts.push(cur_part);
        }

        if camel_parts.len() > 1 {
            for part in camel_parts {
                if part.len() >= 2 {
                    result.push(part.to_lowercase());
                }
            }
        }
    }

    result
}

#[derive(Debug, Clone, Default)]
pub struct Bm25Index {
    pub doc_count: usize,
    pub avg_dl: f64,
    pub doc_lens: BTreeMap<String, usize>,
    pub postings: BTreeMap<String, Vec<(String, usize)>>, // term -> list of (doc_id, tf)
}

impl Bm25Index {
    pub fn build(docs: &[(String, String)]) -> Self {
        let doc_count = docs.len();
        let mut doc_lens = BTreeMap::new();
        let mut term_freqs: BTreeMap<String, BTreeMap<String, usize>> = BTreeMap::new();
        let mut total_len = 0usize;

        for (doc_id, content) in docs {
            let tokens = tokenize(content);
            let dl = tokens.len();
            doc_lens.insert(doc_id.clone(), dl);
            total_len += dl;

            let mut tf_map: BTreeMap<String, usize> = BTreeMap::new();
            for t in tokens {
                *tf_map.entry(t).or_insert(0) += 1;
            }

            for (term, tf) in tf_map {
                term_freqs.entry(term).or_default().insert(doc_id.clone(), tf);
            }
        }

        let avg_dl = if doc_count > 0 {
            total_len as f64 / doc_count as f64
        } else {
            0.0
        };

        let mut postings = BTreeMap::new();
        for (term, map) in term_freqs {
            let list: Vec<(String, usize)> = map.into_iter().collect();
            postings.insert(term, list);
        }

        Self {
            doc_count,
            avg_dl,
            doc_lens,
            postings,
        }
    }

    pub fn search(&self, query: &str, top_k: usize) -> Vec<(String, f64)> {
        let query_tokens = tokenize(query);
        if query_tokens.is_empty() || self.doc_count == 0 {
            return Vec::new();
        }

        let k1 = 1.5;
        let b = 0.75;
        let mut scores: BTreeMap<String, f64> = BTreeMap::new();

        for term in query_tokens {
            if let Some(posting_list) = self.postings.get(&term) {
                let df = posting_list.len() as f64;
                let idf = ((self.doc_count as f64 - df + 0.5) / (df + 0.5) + 1.0).ln().max(0.0);

                for (doc_id, tf) in posting_list {
                    let dl = *self.doc_lens.get(doc_id).unwrap_or(&1) as f64;
                    let tf_f = *tf as f64;
                    let denom = tf_f + k1 * (1.0 - b + b * (dl / self.avg_dl));
                    if denom > 0.0 {
                        let score_contrib = idf * (tf_f * (k1 + 1.0)) / denom;
                        *scores.entry(doc_id.clone()).or_insert(0.0) += score_contrib;
                    }
                }
            }
        }

        let mut sorted: Vec<(String, f64)> = scores.into_iter().collect();
        sorted.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        sorted.truncate(top_k);
        sorted
    }

    pub fn save(&self, mem_dir: &Path) -> Result<(), String> {
        let index_dir = mem_dir.join("index");
        std::fs::create_dir_all(&index_dir).map_err(|e| e.to_string())?;
        let file_path = index_dir.join("bm25.json");

        let mut map = BTreeMap::new();
        map.insert("doc_count".to_string(), pjson::Value::Float(self.doc_count as f64));
        map.insert("avg_dl".to_string(), pjson::Value::Float(self.avg_dl));

        let mut dl_map = BTreeMap::new();
        for (k, v) in &self.doc_lens {
            dl_map.insert(k.clone(), pjson::Value::Float(*v as f64));
        }
        map.insert("doc_lens".to_string(), pjson::Value::Obj(dl_map));

        let mut postings_map = BTreeMap::new();
        for (term, list) in &self.postings {
            let mut list_vals = Vec::new();
            for (doc_id, tf) in list {
                let mut p_map = BTreeMap::new();
                p_map.insert("doc".to_string(), pjson::Value::Str(doc_id.clone()));
                p_map.insert("tf".to_string(), pjson::Value::Float(*tf as f64));
                list_vals.push(pjson::Value::Obj(p_map));
            }
            postings_map.insert(term.clone(), pjson::Value::Arr(list_vals));
        }
        map.insert("postings".to_string(), pjson::Value::Obj(postings_map));

        let json_str = pjson::dumps(&pjson::Value::Obj(map));
        crate::store::write_atomic(&file_path, json_str.as_bytes())
    }

    pub fn load(mem_dir: &Path) -> Result<Self, String> {
        let file_path = mem_dir.join("index").join("bm25.json");
        if !file_path.exists() {
            return Ok(Self::default());
        }
        let bytes = std::fs::read(&file_path).map_err(|e| e.to_string())?;
        let s = String::from_utf8(bytes).map_err(|e| e.to_string())?;
        let val = pjson::parse(&s)?;

        let doc_count = match val.get("doc_count").and_then(|v| v.as_f64()) {
            Some(n) => n as usize,
            None => match val.get("doc_count").and_then(|v| v.as_int()) {
                Some(i) => i as usize,
                None => 0,
            },
        };

        let avg_dl = match val.get("avg_dl").and_then(|v| v.as_f64()) {
            Some(n) => n,
            None => match val.get("avg_dl").and_then(|v| v.as_int()) {
                Some(i) => i as f64,
                None => 0.0,
            },
        };

        let mut doc_lens = BTreeMap::new();
        if let Some(pjson::Value::Obj(dl_map)) = val.get("doc_lens") {
            for (k, v) in dl_map {
                let n = v.as_f64().unwrap_or_else(|| v.as_int().map(|i| i as f64).unwrap_or(0.0));
                doc_lens.insert(k.clone(), n as usize);
            }
        }

        let mut postings = BTreeMap::new();
        if let Some(pjson::Value::Obj(post_map)) = val.get("postings") {
            for (term, v) in post_map {
                if let pjson::Value::Arr(arr) = v {
                    let mut list = Vec::new();
                    for item in arr {
                        if let pjson::Value::Obj(o) = item {
                            let doc = match o.get("doc").and_then(|v| v.as_str()) {
                                Some(s) => s.to_string(),
                                None => continue,
                            };
                            let tf = match o.get("tf") {
                                Some(v) => v.as_f64().map(|n| n as usize).unwrap_or_else(|| v.as_int().map(|i| i as usize).unwrap_or(0)),
                                None => 0,
                            };
                            list.push((doc, tf));
                        }
                    }
                    postings.insert(term.clone(), list);
                }
            }
        }

        Ok(Self {
            doc_count,
            avg_dl,
            doc_lens,
            postings,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_tokenization() {
        let tokens = tokenize("checkSecretFile snake_case 123 a");
        assert!(tokens.contains(&"checksecretfile".to_string()));
        assert!(tokens.contains(&"check".to_string()));
        assert!(tokens.contains(&"secret".to_string()));
        assert!(tokens.contains(&"file".to_string()));
        assert!(tokens.contains(&"snake".to_string()));
        assert!(tokens.contains(&"case".to_string()));
        assert!(tokens.contains(&"123".to_string()));
        assert!(!tokens.contains(&"a".to_string()));
    }

    #[test]
    fn test_bm25_ranking() {
        let docs = vec![
            ("doc1".to_string(), "rust programming language fast safe".to_string()),
            ("doc2".to_string(), "python programming language dynamic".to_string()),
        ];
        let index = Bm25Index::build(&docs);
        let results = index.search("rust fast", 2);
        assert!(!results.is_empty());
        assert_eq!(results[0].0, "doc1");
    }

    #[test]
    fn test_save_load() {
        let pid = std::process::id();
        let test_dir = tools::test_scratch_dir(&format!("pmem_bm25_test_{pid}"));
        let _ = std::fs::remove_dir_all(&test_dir);

        let docs = vec![
            ("d1".to_string(), "hello world testing bm25 index serialization".to_string()),
        ];
        let index = Bm25Index::build(&docs);
        index.save(&test_dir).unwrap();

        let loaded = Bm25Index::load(&test_dir).unwrap();
        assert_eq!(loaded.doc_count, 1);
        assert_eq!(loaded.doc_lens.get("d1"), Some(&6));

        let _ = std::fs::remove_dir_all(&test_dir);
    }
}
